"""Score Python structure after sending the reader's proposals through Rust export."""

import json
import sys
import tempfile
import urllib.request
from pathlib import Path

from published import FENCE, base, same_tree, splits
from reader import server, upload


def send(api, path, data, method="POST"):
    req = urllib.request.Request(
        api + path,
        json.dumps(data).encode(),
        {"Content-Type": "application/json"},
        method=method,
    )
    with urllib.request.urlopen(req) as response:
        return json.load(response)


def score(api, trial, plan):
    attempted = before = after = 0
    for n in splits:
        if str(n) not in plan:
            continue
        left, right = trial["pages"][n - 1 : n + 1]
        for reading in (left, right):
            send(api, f"/pages/{reading['page']}", {"md": reading["md"]}, "PUT")
        saved = send(
            api,
            "/save",
            {
                "pages": [n, n + 1],
                "chapter": "Join",
                "mode": "new",
                "onlyDone": False,
                "joins": {str(n): plan[str(n)]},
            },
        )
        text = Path(saved["path"]).read_text()
        index = len(list(FENCE.finditer(left["md"]))) - 1
        blocks = list(FENCE.finditer(text))
        assert len(blocks) == index + len(list(FENCE.finditer(right["md"])))
        first, rest = blocks[index][3].split("\n", 1)
        expected = study["samples"][n - 1]["code"][-1] + study["samples"][n]["code"][0]
        attempted += 1
        before += left["tree"]
        after += same_tree(expected, f"```\n{first}\n```", f"```\n{rest}\n```")
    return attempted, before, after


study = json.loads((base / "study.json").read_text())
results = [json.loads(line) for line in Path(sys.argv[1]).read_text().splitlines()]
suggestions = next(row["suggestions"] for row in results if row["suite"] == "published")
with tempfile.TemporaryDirectory() as tmp, server(Path(tmp)) as url:
    doc = upload(url, "Joins.pdf", (base / "source.pdf").read_bytes())
    api = url + "/api/docs/" + doc["id"]
    for n in splits:
        for page in (n, n + 1):
            send(api, "/alternative", {"page": page, "engine": "chandra"})
            send(
                api,
                "/choices",
                {"page": page, "engine": "chandra", "base": "lightOn"},
                "PUT",
            )
    print("engine,candidates,original_tree_matches,export_tree_matches")
    for row in study["rows"]:
        counts = []
        for trial in row["trials"]:
            plan = next(
                s["joins"]
                for s in suggestions
                if s["engine"] == row["engine"] and s["trial"] == trial["trial"]
            )
            counts.append(score(api, trial, plan))
        print(row["engine"], *map(sum, zip(*counts, strict=True)), sep=",")
