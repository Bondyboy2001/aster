"""Run only the local converters, then reuse the published study grader."""
import json
import subprocess
import time
from pathlib import Path

import published

root = Path(__file__).resolve().parents[1]
key = published.blake3(published.pdf.read_bytes()).hexdigest()[:16]
for engine in ("pdftotext", "pdfium", "pymupdf4llm"):
    for trial in range(1, 4):
        start = time.perf_counter()
        result = subprocess.check_output([
            root / ".direct/bin/python", root / "scripts/direct.py", engine, published.pdf
        ])
        elapsed = time.perf_counter() - start
        pages = json.loads(result)
        if len(pages) != 36 or not all(isinstance(p, str) for p in pages):
            raise ValueError(f"Invalid output from {engine}")
        data = dict(id=key, trial=trial, finished=True, elapsed=elapsed, warmup=0,
                    pages=[dict(page=i, md=p) for i, p in enumerate(pages, 1)])
        path = published.base / f"{engine}-{trial}.json"
        path.with_suffix(".tmp").write_text(json.dumps(data))
        path.with_suffix(".tmp").replace(path)
        print(engine, trial, round(elapsed, 3), flush=True)
published.main()
