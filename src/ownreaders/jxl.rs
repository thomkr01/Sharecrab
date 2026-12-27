//! JPEG XL: pictures and animations.

use super::{Colours, Curve, Frames};
use image::{DynamicImage, ImageBuffer, RgbaImage};
use jxl::api::{AlphaMode, Endianness, Event, ExtraChannel, JxlBasicInfo, JxlBitDepth, JxlColorEncoding, JxlColorProfile, JxlColorType, JxlDataFormat, JxlDecoder, JxlDecoderOptions, JxlOutputBuffer, JxlParallelRunner, JxlParallelRunnerFun, JxlPixelFormat, JxlTransferFunction, ProfileLevel};
use moxcms::{ColorProfile, Layout};

/// Whether a file that starts like this is one: the picture alone, or in a file with more about it.
pub fn is_one(start: &[u8]) -> bool {
    start.starts_with(b"\xff\x0a") || start.starts_with(b"\0\0\0\x0cJXL \r\n\x87\n")
}

fn dimensions(about: &JxlBasicInfo) -> Result<(u32, u32), String> {
    Ok((about.size.0.try_into().map_err(|_| super::TOO_LARGE)?, about.size.1.try_into().map_err(|_| super::TOO_LARGE)?))
}

fn said(e: jxl::error::Error) -> String {
    format!("This picture is damaged ({e})")
}

const CUT_OFF: &str = "This picture is damaged (its end is missing)";

/// A decoder that has read what the file says about the picture.
fn open(file: &mut &[u8]) -> Result<JxlDecoder, String> {
    let mut how = JxlDecoderOptions::default();
    how.alpha_mode = AlphaMode::Unpremultiplied;
    how.max_profile_level = ProfileLevel::Main10;
    // (Of a frame too: one can be larger than the picture.)
    how.sample_limit = Some(crate::colours::LIMIT as usize);
    let mut decoder = JxlDecoder::new(how);
    match decoder.process(file, None, None).map_err(said)? {
        Event::BasicInfo => Ok(decoder),
        _ => Err(CUT_OFF.into()),
    }
}

/// What the numbers of a picture are kept as while it's read.
#[derive(Clone, Copy, PartialEq)]
enum Numbers {
    Eight,
    Sixteen,
    /// Light above white has no end.
    Float,
}

pub fn moves(mut file: &[u8]) -> Result<bool, String> {
    Ok(open(&mut file)?.basic_info().ok_or(CUT_OFF)?.animation.is_some())
}

pub fn read(mut file: &[u8], to: &mut Frames) -> Result<(), String> {
    let mut decoder = open(&mut file)?;
    let about = decoder.basic_info().ok_or(CUT_OFF)?.clone();
    let size = dimensions(&about)?;
    to.room(size)?;
    let own = decoder.embedded_color_profile().ok_or(CUT_OFF)?;
    if own.is_cmyk() {
        let JxlColorProfile::Icc(inks) = own else { return Err("This picture is damaged".into()) };
        let inks = ColorProfile::new_from_slice(inks).map_err(|e| format!("This picture is damaged ({e})"))?;
        return in_inks(decoder, file, &about, size, &inks, to);
    }
    let grey = own.channels() == 1;
    let light = matches!(own.transfer_function(), Some(JxlTransferFunction::PQ | JxlTransferFunction::HLG | JxlTransferFunction::Linear));
    // More than 8 bits a colour take more room. Where that is too much, fewer have to do.
    let has_room = |bytes| crate::colours::room_to_read(size.0 as u64 * size.1 as u64, bytes);
    let numbers = match about.bit_depth {
        JxlBitDepth::Float { .. } if light && has_room(16) => Numbers::Float,
        JxlBitDepth::Int { bits_per_sample: ..=8 } if !light => Numbers::Eight,
        _ if has_room(8) => Numbers::Sixteen,
        _ => Numbers::Eight,
    };
    let format = match numbers {
        Numbers::Eight => JxlDataFormat::U8 { bit_depth: 8 },
        Numbers::Sixteen => JxlDataFormat::U16 { endianness: Endianness::native(), bit_depth: 16 },
        Numbers::Float => JxlDataFormat::f32(),
    };
    // (A grey profile is only for grey numbers. Light has none.)
    let two = grey && !light;
    set(&mut decoder, &about, if two { JxlColorType::GrayscaleAlpha } else { JxlColorType::Rgba }, format, false)?;
    let colours = colours(decoder.output_color_profile().ok_or(CUT_OFF)?, about.tone_mapping.intensity_target)?;
    let (w, h) = size;
    let long = w as usize * h as usize * if two { 2 } else { 4 };
    while to.more() {
        const DAMAGED: &str = "This picture is damaged";
        let (img, time) = match numbers {
            Numbers::Eight => {
                let mut px = vec![0u8; long];
                let Some(time) = frame(&mut decoder, &mut file, &mut [&mut px], h)? else { break };
                let img = if two { ImageBuffer::from_raw(w, h, px).map(DynamicImage::ImageLumaA8) } else { ImageBuffer::from_raw(w, h, px).map(DynamicImage::ImageRgba8) };
                (img.ok_or(DAMAGED)?, time)
            }
            Numbers::Sixteen => {
                let mut px = vec![0u16; long];
                let Some(time) = frame(&mut decoder, &mut file, &mut [bytemuck::cast_slice_mut(&mut px)], h)? else { break };
                let img = if two { ImageBuffer::from_raw(w, h, px).map(DynamicImage::ImageLumaA16) } else { ImageBuffer::from_raw(w, h, px).map(DynamicImage::ImageRgba16) };
                (img.ok_or(DAMAGED)?, time)
            }
            Numbers::Float => {
                let mut px = vec![0f32; long];
                let Some(time) = frame(&mut decoder, &mut file, &mut [bytemuck::cast_slice_mut(&mut px)], h)? else { break };
                (ImageBuffer::from_raw(w, h, px).map(DynamicImage::ImageRgba32F).ok_or(DAMAGED)?, time)
            }
        };
        to.add(img, &colours, time)?;
        // (Before room is made for the next one.)
        if to.more() && about.animation.is_some() {
            to.room(size)?;
        } else {
            break;
        }
    }
    Ok(())
}

/// Which numbers the decoder is to give. `alpha_apart`: the transparency comes by itself.
fn set(decoder: &mut JxlDecoder, about: &JxlBasicInfo, color_type: JxlColorType, format: JxlDataFormat, alpha_apart: bool) -> Result<(), String> {
    let mut apart = alpha_apart;
    // (Only the first one counts.)
    let extra_channel_format = about.extra_channels.iter().map(|c| (c.ec_type == ExtraChannel::Alpha && std::mem::take(&mut apart)).then_some(format)).collect();
    decoder.set_pixel_format(JxlPixelFormat { color_type, color_data_format: Some(format), extra_channel_format }).map_err(said)
}

/// The next picture of the file, into `to` (the colours, then what comes apart), and how many milliseconds it shows. None: there is no more.
fn frame(decoder: &mut JxlDecoder, file: &mut &[u8], to: &mut [&mut [u8]], h: u32) -> Result<Option<f64>, String> {
    let mut to: Vec<_> = to.iter_mut().map(|part| {
        let row = part.len() / h as usize;
        JxlOutputBuffer::new(part, h as usize, row)
    }).collect();
    let mut time = 0.0;
    loop {
        match decoder.process(file, Some(&mut to), Some(&mut Cores)).map_err(said)? {
            Event::FrameHeader => time = decoder.frame_header().and_then(|f| f.duration).unwrap_or(0.0),
            Event::FrameComplete { .. } => return Ok(Some(time)),
            Event::Complete => return Ok(None),
            Event::BasicInfo => {}
            Event::NeedMoreInput { .. } => return Err(CUT_OFF.into()),
        }
    }
}

/// What the numbers mean that the decoder gives. `brightest`: the nits of the brightest light the picture is made for.
fn colours(given: &JxlColorProfile, brightest: f32) -> Result<Colours, String> {
    let grey = given.channels() == 1;
    let curve = match given.transfer_function() {
        Some(JxlTransferFunction::PQ) => Curve::Pq,
        Some(JxlTransferFunction::HLG) => Curve::Hlg,
        // (255 is what a picture has that isn't made for more: its 1 is white.)
        Some(JxlTransferFunction::Linear) => Curve::Linear((brightest / 255.0).max(1.0)),
        _ if given.same_color_encoding(&JxlColorProfile::Simple(JxlColorEncoding::srgb(grey))) => return Ok(Colours::Profile(None)),
        _ => return Ok(Colours::Profile(given.try_as_icc().and_then(|p| ColorProfile::new_from_slice(&p).ok()))),
    };
    let primaries = if grey { None } else { given.with_linear_tf().and_then(|p| ColorProfile::new_from_slice(&p.try_as_icc()?).ok()) };
    Ok(Colours::Light(curve, primaries.unwrap_or_else(ColorProfile::new_srgb)))
}

/// A picture made for print: how much of four inks each pixel has.
fn in_inks(mut decoder: JxlDecoder, mut file: &[u8], about: &JxlBasicInfo, (w, h): (u32, u32), inks: &ColorProfile, to: &mut Frames) -> Result<(), String> {
    let see_through = about.extra_channels.iter().any(|c| c.ec_type == ExtraChannel::Alpha);
    set(&mut decoder, about, JxlColorType::Cmyk, JxlDataFormat::U8 { bit_depth: 8 }, true)?;
    let all = w as usize * h as usize;
    let (mut px, mut alpha) = (vec![0u8; all * 4], vec![255u8; if see_through { all } else { 0 }]);
    let mut parts = vec![&mut px[..]];
    if see_through {
        parts.push(&mut alpha);
    }
    frame(&mut decoder, &mut file, &mut parts, h)?.ok_or(CUT_OFF)?;
    // (255 is no ink in the file, and all of it in a profile.)
    px.iter_mut().for_each(|v| *v = 255 - *v);
    let change = inks.create_transform_8bit(Layout::Rgba, &ColorProfile::new_srgb(), Layout::Rgba, Default::default()).map_err(|e| format!("This picture's colours can't be read ({e})"))?;
    let mut img = RgbaImage::new(w, h);
    change.transform(&px, &mut img).map_err(|e| e.to_string())?;
    img.pixels_mut().zip(alpha).for_each(|(p, a)| p[3] = a);
    to.add(img.into(), &Colours::Profile(None), 0.0)
}

/// Several parts of a picture at once.
struct Cores;

impl JxlParallelRunner for Cores {
    fn run(&mut self, num: usize, fun: &JxlParallelRunnerFun) -> jxl::error::Result<()> {
        std::thread::scope(|s| {
            let others: Vec<_> = (1..num).map(|n| s.spawn(move || fun(n))).collect();
            let first = fun(0);
            // (One that panicked goes on panicking here, as it would without threads.)
            others.into_iter().map(|t| t.join().unwrap_or_else(|why| std::panic::resume_unwind(why))).fold(first, |all, one| all.and(one))
        })
    }

    fn num_threads(&self) -> usize {
        std::thread::available_parallelism().map_or(1, |n| n.get()).min(crate::cores::MOST)
    }
}
