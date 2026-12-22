//! Isolated private media examples. The source and pictures are the same
//! local assets used for reference captures in the pinned Code – OSS build.
use super::*;
use std::sync::Arc;

const README: &str = r###"# Aurora

A tiny **TypeScript** animation library for moving points along a curve. Inspect the [timeline](src/animation.ts) or jump to [Usage](#usage).

## Usage

```ts
import { interpolate } from "./src/animation";

const start = { x: 0, y: 0 };
const end = { x: 80, y: 40 };
const point = interpolate(start, end, 0.5);
```

> The default timeline runs for 180 ms.

## Parameters

| Name | Type | Description |
| :--- | :--- | :--- |
| `start` | Point | Starting coordinates |
| `end` | Point | Final coordinates |
| `t` | number | Progress from 0 to 1 |

- [x] Interpolate a point
- [x] Keep a frame history
- [ ] Add animation presets

![Oxide mark](mark.png)

[Open the full image](oxide.png)
"###;
impl App {
    pub(crate) fn prepare_media_capture(&mut self, ctx: &Context, scene: &str) {
        let temp = tempfile::Builder::new()
            .prefix("oxide-visual-media-")
            .tempdir()
            .unwrap();
        let root = temp.path().join("aurora");
        fs::create_dir_all(root.join("src")).unwrap();
        fs::write(
            root.join("src/animation.ts"),
            include_str!("../examples/aurora/src/animation.ts"),
        )
        .unwrap();
        fs::write(
            root.join("src/geometry.ts"),
            include_str!("../examples/aurora/src/geometry.ts"),
        )
        .unwrap();
        fs::write(
            root.join("oxide.png"),
            include_bytes!("../assets/oxide.png"),
        )
        .unwrap();
        fs::write(root.join("mark.png"), include_bytes!("../assets/mark.png")).unwrap();
        fs::write(root.join("README.md"), README).unwrap();
        let file = root.join(if scene == "Aurora-Image" {
            "oxide.png"
        } else {
            "README.md"
        });
        *self = App::configured(
            ctx,
            root,
            vec![file],
            None,
            true,
            crate::Settings {
                auto_tools: false,
                sticky_scroll: false,
                ..Default::default()
            },
        );
        // The test context owns the files until all grouped views are closed.
        ctx.data_mut(|d| d.insert_temp(Id::new("media-fixture"), Arc::new(temp)));
        self.visual_test = true;
        self.trusted = true;
        self.banner = false;
        self.ts_partial = Some(false);
        match scene {
            "Aurora-Markdown" => self.action(ctx, MarkdownPreview),
            "Aurora-Markdown-Side" => self.action(ctx, MarkdownBeside),
            _ => {}
        }
    }
    pub(crate) fn media_capture_ready(&self, scene: &str) -> bool {
        if self.project.indexing {
            return false;
        }
        if scene == "Aurora-Image" {
            return self.preview_status().is_some();
        }
        let side = scene == "Aurora-Markdown-Side";
        let doc = self.doc();
        if side && (!doc.view.settled() || doc.syntax.cached_line(0, doc.b.revision).is_none()) {
            return false;
        }
        doc.group_cursor(side).is_some_and(|(_,v)|matches!(v.preview.as_ref(),Some(State::Markdown(md)) if md.ready(doc.b.revision)))
    }
}
