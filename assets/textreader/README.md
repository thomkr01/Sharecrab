# Text reader

The two models and the letter list that `src/textread.rs` puts into the program. They come from PaddleOCR (Apache-2.0).

| File | Source | SHA-256 of the source |
|---|---|---|
| `find-lines` | `PaddlePaddle/PP-OCRv6_tiny_det_onnx`, `inference.onnx` | `193bab7a04fca699a6c82e6abb5b81bdb28177f0abd4062552b04908dafb19f8` |
| `read-line` | `PaddlePaddle/PP-OCRv6_small_rec_onnx`, `inference.onnx` | `5435fd747c9e0efe15a96d0b378d5bd157e9492ed8fd80edf08f30d02fa24634` |
| `letters.txt` | `PaddlePaddle/PaddleOCR`, `ppocr/utils/dict/ppocrv6_dict.txt` | `b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d` |

The weights are in `.data` files, so that the program can use them where they are and needs no second copy in memory. This Python code (package `onnx`) makes the files from the sources:

```python
import onnx
for source, name in [("det.onnx", "find-lines"), ("rec.onnx", "read-line")]:
    onnx.save(onnx.load(source), f"{name}.onnx", save_as_external_data=True, all_tensors_to_one_file=True, location=f"{name}.data", size_threshold=1024)
```
