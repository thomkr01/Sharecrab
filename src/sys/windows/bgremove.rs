//! Runs a model with Windows ML, which is part of Windows, on the graphics card or on the processor.

use crate::bgremove::{size_of, Answer};
use std::io::{Error, Read, Result as Io, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use windows::AI::MachineLearning::*;

/// What the model says about the picture that `input` makes in the size (width, height) that it takes. On the
/// graphics card another program runs it (`--run-model`): the driver keeps memory and threads until its program ends.
pub fn answer(model: &Path, gpu: bool, input: impl FnOnce(u32, u32) -> Vec<f32>) -> Result<Answer, String> {
    if !gpu {
        return run(model, LearningModelDeviceKind::Cpu, input);
    }
    let start = || Command::new(crate::os::files::own_program()?).arg(RUN_MODEL).arg(model).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn();
    let mut other = start().map_err(|e| e.to_string())?;
    let (to, from) = (other.stdin.take(), other.stdout.take());
    // It is ended when it takes too long, and in any case once `ended` is let go of.
    let (ended, end) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || {
        let _ = end.recv_timeout(LONGEST);
        let _ = other.kill();
        let _ = other.wait();
    });
    let answer = match (to, from) {
        (Some(to), Some(from)) => ask(from, to, input).unwrap_or_else(|e| Err(format!("the program for the graphics card stopped: {e}"))),
        _ => Err("the program for the graphics card has no input or output".into()),
    };
    drop(ended);
    answer
}

pub const RUN_MODEL: &str = "--run-model";

/// The graphics card gets this long. Then the processor does it.
const LONGEST: std::time::Duration = std::time::Duration::from_secs(120);

/// `--run-model <model>`: the other side of `answer`.
pub fn serve(model: &Path) {
    std::panic::set_hook(Box::new(|_| std::process::exit(1)));
    // (Also when Sharecrab ended meanwhile.)
    std::thread::spawn(|| {
        std::thread::sleep(LONGEST);
        std::process::exit(1);
    });
    // (An error here means that nobody listens any more.)
    let _ = reply(model, LearningModelDeviceKind::DirectXHighPerformance, std::io::stdin().lock(), std::io::stdout().lock());
}

/// Two numbers begin each message. First the size of the picture comes out, then its numbers go in, and then
/// the answer comes out: how many sides its shape has and how many numbers it is, the shape, and the
/// numbers. [0, 0] and a text: an error.
fn reply(model: &Path, kind: LearningModelDeviceKind, mut from: impl Read, mut to: impl Write) -> Io<()> {
    let mut asked = Ok(());
    let answer = run(model, kind, |w, h| {
        let mut picture = Vec::new();
        asked = to.write_all(&head(w, h)).and_then(|()| to.flush()).and_then(|()| from.read_to_end(&mut picture)).map(|_| ());
        floats(&picture)
    });
    asked?;
    match answer {
        Ok(Answer { mask, shape }) => {
            to.write_all(&head(shape.len() as u32, mask.len() as u32))?;
            to.write_all(&shape.iter().flat_map(|n| n.to_le_bytes()).collect::<Vec<_>>())?;
            to.write_all(&mask.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>())?;
        }
        Err(why) => {
            to.write_all(&head(0, 0))?;
            to.write_all(why.as_bytes())?;
        }
    }
    to.flush()
}

/// The other side of `reply`.
fn ask(mut from: impl Read, mut to: impl Write, input: impl FnOnce(u32, u32) -> Vec<f32>) -> Io<Result<Answer, String>> {
    let next = |from: &mut dyn Read| -> Io<Result<(u32, u32), String>> {
        let mut head = [0u8; 8];
        from.read_exact(&mut head)?;
        let n = |i: usize| u32::from_le_bytes([head[i], head[i + 1], head[i + 2], head[i + 3]]);
        if n(0) > 0 {
            return Ok(Ok((n(0), n(4))));
        }
        let mut why = Vec::new();
        from.read_to_end(&mut why)?;
        Ok(Err(String::from_utf8_lossy(&why).into_owned()))
    };
    let (w, h) = match next(&mut from)? {
        Ok(size) => size,
        Err(why) => return Ok(Err(why)),
    };
    to.write_all(&input(w, h).iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>())?;
    drop(to);
    let (sides, numbers) = match next(&mut from)? {
        Ok((sides, numbers)) => (sides as usize, numbers as usize),
        Err(why) => return Ok(Err(why)),
    };
    let mut rest = Vec::new();
    from.read_to_end(&mut rest)?;
    let (shape, mask) = rest.split_at_checked(sides * 8).filter(|(_, mask)| mask.len() == numbers * 4).ok_or_else(|| Error::other("half an answer"))?;
    Ok(Ok(Answer { mask: floats(mask), shape: shape.chunks_exact(8).map(|b| i64::from_le_bytes(b.try_into().unwrap_or_default())).collect() }))
}

fn head(a: u32, b: u32) -> [u8; 8] {
    ((b as u64) << 32 | a as u64).to_le_bytes()
}

fn floats(bytes: &[u8]) -> Vec<f32> {
    bytes.chunks_exact(4).map(|b| f32::from_le_bytes(b.try_into().unwrap_or_default())).collect()
}

fn run(model: &Path, kind: LearningModelDeviceKind, input: impl FnOnce(u32, u32) -> Vec<f32>) -> Result<Answer, String> {
    use windows::core::{Interface, HSTRING};
    let e = |e: windows::core::Error| e.to_string();
    // (Else the second model crashes, when the thread of the first one has ended.)
    crate::rec_native::keep_com();
    let m = LearningModel::LoadFromFilePath(&HSTRING::from(model.as_os_str())).map_err(|x| format!("the model can't be read: {x}"))?;
    let taken = m.InputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let output = m.OutputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let desc: TensorFeatureDescriptor = taken.cast().map_err(|_| "the model doesn't take a picture".to_string())?;
    let shape: Vec<i64> = desc.Shape().map_err(e)?.into_iter().collect();
    let (w, h) = size_of(&shape)?;
    let tensor = TensorFloat::CreateFromShapeArrayAndDataArray(&[1, 3, h as i64, w as i64], &input(w, h)).map_err(e)?;
    // (Its "Default" is the processor.)
    let session = LearningModelSession::CreateFromModelOnDevice(&m, &LearningModelDevice::Create(kind).map_err(e)?).map_err(e)?;
    let binding = LearningModelBinding::CreateFromSession(&session).map_err(e)?;
    binding.Bind(&taken.Name().map_err(e)?, &tensor).map_err(e)?;
    let result = session.Evaluate(&binding, &HSTRING::from("sharecrab")).map_err(|x| format!("the model didn't run: {x}"))?;
    let out: TensorFloat = result.Outputs().map_err(e)?.Lookup(&output.Name().map_err(e)?).map_err(e)?.cast().map_err(e)?;
    let shape: Vec<i64> = out.Shape().map_err(e)?.into_iter().collect();
    let view = out.GetAsVectorView().map_err(e)?;
    let mut mask = vec![0f32; view.Size().map_err(e)? as usize];
    view.GetMany(0, &mut mask).map_err(e)?;
    Ok(Answer { mask, shape })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A model that adds up red, twice the green and four times the blue of a picture of 16 × 8.
    const MODEL: &[u8] = b"\x08\x07:k\x0a\x0f\x0a\x01x\x0a\x01w\x12\x01y\x22\x04Conv\x12\x01g*\x1b\x08\x01\x08\x03\x08\x01\x08\x01\x10\x01B\x01wJ\x0c\x00\x00\x80?\x00\x00\x00@\x00\x00\x80@Z\x1b\x0a\x01x\x12\x16\x0a\x14\x08\x01\x12\x10\x0a\x02\x08\x01\x0a\x02\x08\x03\x0a\x02\x08\x08\x0a\x02\x08\x10b\x1b\x0a\x01y\x12\x16\x0a\x14\x08\x01\x12\x10\x0a\x02\x08\x01\x0a\x02\x08\x01\x0a\x02\x08\x08\x0a\x02\x08\x10B\x04\x0a\x00\x10\x0b";

    /// `reply` on a thread, asked as the other program is.
    fn asked(model: &Path, kind: LearningModelDeviceKind) -> Result<Answer, String> {
        let ((from, to), (from2, to2)) = (std::io::pipe().unwrap(), std::io::pipe().unwrap());
        std::thread::scope(|s| {
            s.spawn(|| reply(model, kind, from, to2));
            ask(from2, to, |w, h| (0..w * h * 3).map(|n| n as f32 / 100.).collect()).unwrap()
        })
    }

    /// The program can end in the middle of its answer.
    #[test]
    fn half_an_answer_is_none() {
        let whole = [&head(16, 8)[..], &head(2, 3), &2i64.to_le_bytes(), &1i64.to_le_bytes(), &[0; 12]].concat();
        let asked = |n: usize| ask(&whole[..n], Vec::new(), |w, h| vec![0.; (w * h * 3) as usize]);
        assert!(asked(whole.len()).unwrap().is_ok_and(|a| a.shape == [2, 1] && a.mask == [0.; 3]));
        assert!((0..whole.len()).all(|n| asked(n).is_err()));
    }

    #[test]
    fn the_card_and_the_processor_agree() {
        let file = std::env::temp_dir().join(format!("sharecrab-model-{}.onnx", crate::naming::random_u64()));
        std::fs::write(&file, MODEL).unwrap();
        let processor = asked(&file, LearningModelDeviceKind::Cpu).unwrap();
        assert_eq!(processor.shape, [1, 1, 8, 16]);
        // (Green begins 1.28 after red, and blue 2.56.)
        assert!(processor.mask.iter().enumerate().all(|(n, v)| (v - (n as f32 * 0.07 + 1.28 * 10.)).abs() < 1e-3), "{:?}", processor.mask);
        match asked(&file, LearningModelDeviceKind::DirectXHighPerformance) {
            Ok(card) => assert!(card.shape == processor.shape && card.mask.iter().zip(&processor.mask).all(|(a, b)| (a - b).abs() < 1e-3)),
            Err(why) => crate::rec_native::tests::say(&format!("the_card_and_the_processor_agree: only the processor, {why}")),
        }
        std::fs::write(&file, "no model").unwrap();
        assert!(asked(&file, LearningModelDeviceKind::Cpu).is_err_and(|why| why.starts_with("the model can't be read")));
        std::fs::remove_file(&file).unwrap();
    }
}
