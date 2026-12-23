//! Runs a model with the engine that also reads the text in pictures, on the processor.

use crate::bgremove::{size_of, Answer};
use rten::{Dimension, Model, RunOptions, ThreadPool, Value};
use rten_tensor::{prelude::*, NdTensor, Tensor};
use std::path::Path;
use std::sync::Arc;

/// What the model says about the picture that `input` makes in the size (width, height) that it takes.
pub fn answer(model: &Path, _gpu: bool, input: impl FnOnce(u32, u32) -> Vec<f32>) -> Result<Answer, String> {
    let model = Model::load_file(model).map_err(|e| format!("the model can't be read: {e}"))?;
    let (Some(taken), Some(given)) = (model.input_ids().first().copied(), model.output_ids().first().copied()) else {
        return Err("the model doesn't take a picture".into());
    };
    let shape = model.node_info(taken).and_then(|i| i.shape()).unwrap_or_default();
    let shape: Vec<i64> = shape.iter().map(|d| if let Dimension::Fixed(n) = d { *n as i64 } else { -1 }).collect();
    let (w, h) = size_of(&shape)?;
    let picture = NdTensor::from_data([1, 3, h as usize, w as usize], input(w, h));
    // (Threads of its own, so that none stay behind.)
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let mut options = RunOptions::default();
    options.thread_pool = Some(Arc::new(ThreadPool::with_num_threads(threads)));
    let mut out: Vec<Value> = model.run(vec![(taken, picture.into())], &[given], Some(options)).map_err(|e| format!("the model didn't run: {e}"))?;
    let out: Tensor<f32> = out.remove(0).try_into().map_err(|_| "the model doesn't answer with a picture".to_string())?;
    Ok(Answer { shape: out.shape().iter().map(|n| *n as i64).collect(), mask: out.to_vec() })
}
