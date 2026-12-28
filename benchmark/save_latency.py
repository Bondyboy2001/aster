"""Compare ten-page saves with a separately flushed file on the same volume."""

import fcntl
import json
import re
import tempfile
import time
import urllib.request
from pathlib import Path

from reader import seed, server


def measure(operation):
    start = time.perf_counter()
    operation()
    return round((time.perf_counter() - start) * 1000, 3)


with tempfile.TemporaryDirectory() as tmp:
    home = Path(tmp)
    seed(home)
    output = home / "notes"
    output.mkdir()
    with server(home) as url:
        docs = json.load(urllib.request.urlopen(url + "/api/docs"))
        for doc in sorted(docs, key=lambda d: d["pages"]):
            api = url + "/api/docs/" + doc["id"]
            index = json.load(urllib.request.urlopen(api + "/index"))
            assert len(index["done"]) == doc["pages"]
            request = urllib.request.Request(
                api + "/save",
                json.dumps(
                    {
                        "folder": str(output),
                        "onlyDone": False,
                        "mode": "new",
                        "pages": [11, 20],
                    }
                ).encode(),
                {"Content-Type": "application/json"},
            )
            for i in range(12):
                result = {}

                def save(request=request, result=result):
                    result.update(json.load(urllib.request.urlopen(request)))

                def flush(doc=doc, i=i):
                    with (output / f"comparison-{doc['pages']}-{i}").open("xb") as file:
                        file.write(b"x" * 40000)
                        file.flush()
                        fcntl.fcntl(file, fcntl.F_FULLFSYNC)

                operations = [("save", save), ("flush", flush)]
                if i % 2:
                    operations.reverse()
                times = {name: measure(fn) for name, fn in operations}
                content = Path(result["path"]).read_text()
                assert list(
                    map(int, re.findall(r"^# Section (\d+) of ", content, re.MULTILINE))
                ) == list(range(11, 21))
                print(json.dumps(dict(pages=doc["pages"], trial=i + 1, **times)))
