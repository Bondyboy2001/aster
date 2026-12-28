1. Run `modal setup` once to log in to Modal.
2. Run `sh cloud/deploy.sh` to deploy the OCR server and write Aster's connection file (`~/Library/Application Support/aster/ocr.json`).
   For another engine, pass its name to the script, for example `sh cloud/deploy.sh glm` or `sh cloud/deploy.sh nanonets`. Other choices include `oxr`, `surya`, `chandra`, `xiaomi`, `unlimited`, `paddle`, `ocria` and `indra`. Each writes its own file beside `ocr.json`.

If the connection file is lost, run `ROTATE_KEY=1 sh cloud/deploy.sh` to replace the API key.

OCRia-nano and Indra use Modal CPU containers. Each image installs the pinned
model weights so the container can start from its image cache.
