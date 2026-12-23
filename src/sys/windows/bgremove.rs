//! Runs a model with Windows ML, which is part of Windows and uses the graphics card when it can.

use crate::bgremove::{size_of, Answer};
use std::path::Path;

/// What the model says about the picture that `input` makes in the size (width, height) that it takes.
pub fn answer(model: &Path, gpu: bool, input: impl FnOnce(u32, u32) -> Vec<f32>) -> Result<Answer, String> {
    use windows::core::{Interface, HSTRING};
    use windows::AI::MachineLearning::*;
    let e = |e: windows::core::Error| e.to_string();
    unsafe {
        let _ = windows::Win32::System::Com::CoInitializeEx(None, windows::Win32::System::Com::COINIT_MULTITHREADED);
    }
    let m = LearningModel::LoadFromFilePath(&HSTRING::from(model.as_os_str())).map_err(|x| format!("the model can't be read: {x}"))?;
    let taken = m.InputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let output = m.OutputFeatures().map_err(e)?.GetAt(0).map_err(e)?;
    let desc: TensorFeatureDescriptor = taken.cast().map_err(|_| "the model doesn't take a picture".to_string())?;
    let shape: Vec<i64> = desc.Shape().map_err(e)?.into_iter().collect();
    let (w, h) = size_of(&shape)?;
    let tensor = TensorFloat::CreateFromShapeArrayAndDataArray(&[1, 3, h as i64, w as i64], &input(w, h)).map_err(e)?;
    let kind = if gpu { LearningModelDeviceKind::Default } else { LearningModelDeviceKind::Cpu };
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
