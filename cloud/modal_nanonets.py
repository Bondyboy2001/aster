"""Nanonets-OCR-s whole-page OCR. Deploy with sh cloud/deploy.sh nanonets."""

import modal

import modal_vllm

MODEL = "nanonets/Nanonets-OCR-s"
MODEL_REVISION = "3baad182cc87c65a1861f0c30357d3467e978172"
PAGES = 1

# Match the checkpoint. Newer Transformers produced garbled text on the test page.
image = modal_vllm.image(
    "python -m pip install 'transformers==4.52.4' 'huggingface-hub<1' 'tokenizers==0.21.4'"
)
app = modal.App("orchid-ocr-nanonets")


@app.function(**modal_vllm.downloader(image))
def download():
    modal_vllm.download(MODEL, MODEL_REVISION)


@app.function(
    image=image, gpu=modal_vllm.A10G_OR_L4, timeout=900,
    scaledown_window=modal_vllm.IDLE_SECONDS, max_containers=2,
    volumes={"/weights": modal_vllm.weights},
    secrets=[modal.Secret.from_name("orchid-ocr")],
)
@modal.concurrent(max_inputs=PAGES + 2, target_inputs=2)
@modal.asgi_app()
def serve():
    import asyncio
    import base64
    import io

    import torch
    from PIL import Image
    from transformers import AutoProcessor, Qwen2_5_VLForConditionalGeneration

    import adapter

    path = modal_vllm.model_dir(MODEL, MODEL_REVISION)
    processor = AutoProcessor.from_pretrained(path)
    model = Qwen2_5_VLForConditionalGeneration.from_pretrained(
        path, torch_dtype=torch.bfloat16, attn_implementation="sdpa"
    ).to("cuda").eval()
    lock = asyncio.Lock()

    async def ready():
        return True

    def parse(body):
        data = base64.b64decode(adapter.image_data(body), validate=True)
        prompt = body["messages"][0]["content"][-1]["text"]
        return data, prompt, adapter.temperature(body), min(int(body["max_tokens"]), 6144)

    @torch.inference_mode()
    def generate(data, prompt, temperature, limit):
        image = Image.open(io.BytesIO(data)).convert("RGB")
        messages = [{"role": "user", "content": [
            {"type": "image"}, {"type": "text", "text": prompt},
        ]}]
        text = processor.apply_chat_template(messages, tokenize=False, add_generation_prompt=True)
        inputs = processor(text=[text], images=[image], return_tensors="pt").to("cuda")
        sampling = {"do_sample": True, "temperature": temperature} if temperature else {"do_sample": False}
        result = model.generate(**inputs, max_new_tokens=limit, **sampling)
        tokens = result[0, inputs.input_ids.shape[1]:]
        return [processor.decode(tokens.cpu().tolist(), skip_special_tokens=True)], len(tokens) == limit

    async def read(page):
        async with lock:
            return await asyncio.to_thread(generate, *page)

    return adapter.serve(MODEL, ready, parse, read)
