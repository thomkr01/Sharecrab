//! Printing, through the desktop's own print window.

use std::{
    collections::HashMap,
    io::{Seek, Write},
};

use anyhow::{Context, Result, bail};
use ashpd::zbus::{
    self, Proxy,
    wire::{Fd, OwnedObjectPath, OwnedVariant, Type, Variant},
};
use flate2::{Compression, write::ZlibEncoder};
use futures_lite::{StreamExt, future::block_on};
use image::RgbaImage;
use serde::Serialize;

use super::{portal, session};
use crate::Can;

pub fn can() -> Can {
    if session().is_some() && block_on(portal::has("Print")) {
        Can::Yes
    } else {
        Can::No
    }
}

/// Lets the person choose a printer and paper, then prints the picture as large
/// as the paper allows. Waits for the person, who may also close the window:
/// that is no error.
pub fn picture(title: &str, picture: &RgbaImage) -> Result<()> {
    block_on(async {
        let connection = portal::connect().await?;
        portal::unless_gone(&connection, async {
            // No window of ours has to stay behind the print window.
            let parent = "";
            let way = if picture.width() > picture.height() {
                "landscape"
            } else {
                "portrait"
            };
            let settings = Named::from([("orientation", Variant::from(way))]);
            let paper = Named::from([("Orientation", Variant::from(way))]);
            let question = (parent, title, settings, paper, options("choose"));
            let Some(mut chosen) = ask(&connection, "PreparePrint", "choose", &question).await?
            else {
                return Ok(());
            };
            let mut part = |name| chosen.remove(name).with_context(|| format!("no {name}"));
            let page = Page::from(&HashMap::try_from(part("page-setup")?)?);
            let token = u32::try_from(part("token")?)?;

            let mut file = tempfile()?;
            file.write_all(&pdf(picture, &page)?)?;
            file.rewind()?;
            let mut options = options("print");
            options.insert("token", token.into());
            let question = (parent, title, Fd::from(&file), options);
            ask(&connection, "Print", "print", &question).await?;
            Ok(())
        })
        .await
    })
}

type Named<'a> = HashMap<&'a str, Variant<'a>>;
type Answer = HashMap<String, OwnedVariant>;

fn options(request: &str) -> Named<'_> {
    Named::from([("handle_token", Variant::from(request))])
}

/// Asks the portal, and waits until the person has answered. `None` when they
/// closed the window. `ashpd` has these questions too, but it can't read the
/// answer of GTK's print window when that prints to a file.
async fn ask(
    connection: &zbus::Connection,
    method: &str,
    request: &str,
    question: &(impl Serialize + Type),
) -> Result<Option<Answer>> {
    const DESKTOP: &str = "/org/freedesktop/portal/desktop";
    let ours = connection.unique_name().context("no name on the bus")?;
    let ours = ours.trim_start_matches(':').replace('.', "_");
    let answer = format!("{DESKTOP}/request/{ours}/{request}");
    let answer = part_of_portal(connection, answer, "Request").await?;
    // Listened to before the question, so that no answer is missed.
    let mut answers = answer.receive_signal("Response").await?;
    let desktop = part_of_portal(connection, DESKTOP.into(), "Print").await?;
    let _: OwnedObjectPath = desktop.call(method, question).await?;
    let answer = answers.next().await.context("the desktop left")?;
    match answer.body().deserialize::<(u32, Answer)>()? {
        (0, answer) => Ok(Some(answer)),
        // (GTK's window says 2 when Esc closes it.)
        (1, _) => Ok(None),
        (2, _) if method == "PreparePrint" => Ok(None),
        _ => bail!("the desktop could not do it ({method})"),
    }
}

async fn part_of_portal<'a>(
    connection: &zbus::Connection,
    path: String,
    part: &str,
) -> Result<Proxy<'a>> {
    let part = format!("org.freedesktop.portal.{part}");
    Ok(Proxy::new(connection, portal::DESKTOP, path, part).await?)
}

/// A file without a name, which goes away with its last reader.
fn tempfile() -> Result<std::fs::File> {
    let flags = rustix::fs::MemfdFlags::CLOEXEC;
    Ok(rustix::fs::memfd_create("sharecrab-print", flags)?.into())
}

/// The paper as it lies in front of the reader, in the points of a PDF (1/72 inch).
#[derive(Debug, PartialEq)]
struct Page {
    width: f64,
    height: f64,
    left: f64,
    right: f64,
    top: f64,
    bottom: f64,
}

impl From<&Answer> for Page {
    fn from(paper: &Answer) -> Self {
        const A4: (f64, f64) = (210., 297.);
        const MARGIN: f64 = 6.35;
        let points = |name, usual| {
            let value = paper.get(name).and_then(|value| f64::try_from(value).ok());
            value.unwrap_or(usual) * 72. / 25.4
        };
        let mut size = (points("Width", A4.0), points("Height", A4.1));
        // The desktop gives the paper's own size and says beside it how it is turned.
        let way = paper.get("Orientation").and_then(|way| <&str>::try_from(way).ok());
        if way.is_some_and(|way| way.ends_with("landscape")) {
            size = (size.1, size.0);
        }
        Page {
            width: size.0,
            height: size.1,
            left: points("MarginLeft", MARGIN),
            right: points("MarginRight", MARGIN),
            top: points("MarginTop", MARGIN),
            bottom: points("MarginBottom", MARGIN),
        }
    }
}

impl Page {
    /// Where a picture of this size goes: as large as fits between the margins,
    /// in the middle. Left, bottom, width, height.
    fn place(&self, width: u32, height: u32) -> [f64; 4] {
        let (width, height) = (f64::from(width), f64::from(height));
        let room = (
            (self.width - self.left - self.right).max(1.),
            (self.height - self.top - self.bottom).max(1.),
        );
        let scale = (room.0 / width).min(room.1 / height);
        let (width, height) = (width * scale, height * scale);
        [
            self.left + (room.0 - width) / 2.,
            self.bottom + (room.1 - height) / 2.,
            width,
            height,
        ]
    }
}

/// A PDF of one page with the picture on it. Paper is white, so that is what
/// shows through the picture.
fn pdf(picture: &RgbaImage, page: &Page) -> Result<Vec<u8>> {
    let mut colours = ZlibEncoder::new(Vec::new(), Compression::fast());
    for row in picture.rows() {
        let row: Vec<u8> = row
            .flat_map(|pixel| {
                let [red, green, blue, alpha] = pixel.0.map(u32::from);
                [red, green, blue].map(|c| ((c * alpha + 255 * (255 - alpha) + 127) / 255) as u8)
            })
            .collect();
        colours.write_all(&row)?;
    }
    let colours = colours.finish()?;

    let [left, bottom, wide, high] = page.place(picture.width(), picture.height());
    let draw = format!("{wide:.3} 0 0 {high:.3} {left:.3} {bottom:.3} cm /P Do");
    let parts: [(String, &[u8]); 5] = [
        ("<</Type/Catalog/Pages 2 0 R>>".into(), b""),
        ("<</Type/Pages/Kids[3 0 R]/Count 1>>".into(), b""),
        (
            format!(
                "<</Type/Page/Parent 2 0 R/MediaBox[0 0 {:.3} {:.3}]/Resources<</XObject<</P 5 0 R>>>>/Contents 4 0 R>>",
                page.width, page.height
            ),
            b"",
        ),
        (format!("<</Length {}>>", draw.len()), draw.as_bytes()),
        (
            format!(
                "<</Type/XObject/Subtype/Image/Width {}/Height {}/ColorSpace/DeviceRGB/BitsPerComponent 8/Filter/FlateDecode/Length {}>>",
                picture.width(),
                picture.height(),
                colours.len()
            ),
            &colours,
        ),
    ];

    let mut file = b"%PDF-1.4\n".to_vec();
    let mut places = String::new();
    for (number, (about, content)) in parts.iter().enumerate() {
        places += &format!("{:010} 00000 n \n", file.len());
        write!(file, "{} 0 obj\n{about}\n", number + 1)?;
        if !content.is_empty() {
            file.extend_from_slice(b"stream\n");
            file.extend_from_slice(content);
            file.extend_from_slice(b"\nendstream\n");
        }
        file.extend_from_slice(b"endobj\n");
    }
    let (table, count) = (file.len(), parts.len() + 1);
    write!(
        file,
        "xref\n0 {count}\n0000000000 65535 f \n{places}trailer\n<</Size {count}/Root 1 0 R>>\nstartxref\n{table}\n%%EOF\n"
    )?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_picture_fills_the_paper_between_the_margins() {
        let margins = ["MarginTop", "MarginBottom", "MarginLeft", "MarginRight"];
        let mut paper: Answer = margins.map(|name| (name.into(), 25.4.into())).into();
        paper.insert("Width".into(), 254.0.into());
        paper.insert("Height".into(), 508.0.into());
        let page = Page::from(&paper);
        assert_eq!((page.width.round(), page.height.round()), (720., 1440.));
        assert_eq!(page.place(100, 100).map(f64::round), [72., 432., 576., 576.]);

        let way = Variant::from("landscape").try_into().unwrap();
        paper.insert("Orientation".into(), way);
        let turned = Page::from(&paper);
        assert_eq!((turned.width.round(), turned.height.round()), (1440., 720.));
        assert_eq!(turned.place(100, 100).map(f64::round), [432., 72., 576., 576.]);
    }

    /// Each entry of the table at the end points to its part.
    #[test]
    fn the_file_can_be_read() -> Result<()> {
        let file = pdf(&RgbaImage::new(3, 2), &Page::from(&Answer::new()))?;
        let text = String::from_utf8_lossy(&file);
        let table: usize = text.rsplit('\n').nth(2).unwrap().parse()?;
        assert!(file[table..].starts_with(b"xref"));
        let entries = String::from_utf8(file[table..].to_vec())?;
        for number in 1..=5 {
            let place: usize = entries.lines().nth(number + 2).unwrap()[..10].parse()?;
            assert!(file[place..].starts_with(format!("{number} 0 obj").as_bytes()));
        }
        Ok(())
    }
}
