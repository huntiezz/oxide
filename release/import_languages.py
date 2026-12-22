"""Reproduce the native language picker from the pinned Code – OSS manifests."""
import argparse
import json
from pathlib import Path
import subprocess

PIN = "5333c1dd678257d8b3d71cbd683e0923ad2d3d0d"
OUTPUT = Path(__file__).resolve().parents[1] / "assets" / "languages.json"
# Additional modes already recognized by the Oxide editor.
EXTRA = {
    "plaintext": ("Plain Text", "txt"), "code-text-binary": ("Binary", "bin"),
    "csv": ("CSV", "csv"), "graphql": ("GraphQL", "graphql"),
    "kotlin": ("Kotlin", "kt"), "luau": ("Luau", "luau"),
    "svelte": ("Svelte", "svelte"), "toml": ("TOML", "toml"),
    "vue": ("Vue", "vue"), "zig": ("Zig", "zig"),
}
CANONICAL = {
    "handlebars": "hbs", "markdown": "md", "javascriptreact": "jsx",
    "typescriptreact": "tsx", "snippets": "code-snippets", "dotenv": "env",
    "dockercompose": "dockercompose", "git-commit": "git-commit", "git-rebase": "git-rebase",
}


def language_data(src):
    pin = subprocess.check_output(["git", "rev-parse", "HEAD"], cwd=src, text=True).strip()
    if pin != PIN:
        raise ValueError(f"Expected Code – OSS at {PIN}")
    catalog = {}
    for manifest in sorted((src / "extensions").glob("*/package.json")):
        data = json.loads(manifest.read_text(encoding="utf-8-sig"))
        for lang in data.get("contributes", {}).get("languages", []):
            key = lang["id"]
            mode = catalog.setdefault(key, {"id": key, "aliases": [], "extensions": [],
                                            "filenames": [], "patterns": []})
            for prop, field in (("aliases", "aliases"), ("extensions", "extensions"),
                                ("filenames", "filenames"), ("patterns", "filenamePatterns")):
                for value in lang.get(field, []):
                    if value and value not in mode[prop]:
                        mode[prop].append(value)
            if lang.get("aliases"):
                mode["ext"] = (lang.get("extensions") or [key])[0].lstrip(".").lower()
    for key, (title, ext) in EXTRA.items():
        catalog.setdefault(key, {"id": key, "ext": ext, "aliases": [title], "extensions": ["." + ext],
                                 "filenames": [], "patterns": []})
    records = [lang for lang in catalog.values() if lang["aliases"]]
    for mode in records:
        mode["ext"] = CANONICAL.get(mode["id"], mode["ext"])
    records.sort(key=lambda mode: mode["aliases"][0].lower())
    return json.dumps(records, indent=2, ensure_ascii=False) + "\n"


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("source", type=Path)
    cli.add_argument("--check", action="store_true")
    args = cli.parse_args()
    content = language_data(args.source)
    if args.check:
        if OUTPUT.read_text(encoding="utf-8") != content:
            raise SystemExit("Language data differs from the pinned manifests.")
    else:
        OUTPUT.write_text(content, encoding="utf-8", newline="\n")
    print(f"{len(json.loads(content))} language modes")

