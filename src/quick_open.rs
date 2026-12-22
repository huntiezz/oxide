//! Link input and scroll thumb shared by Quick Open and command pickers.
use super::*;
use crate::style::palette as colors;
use egui::scroll_area::ScrollAreaOutput;
use url::Url;

#[derive(Clone, Debug, PartialEq)]
pub(super) enum Link {
    Browser(String),
    File(PathBuf, Option<(usize, usize)>),
}

/// Return a choice for the picker. Parsing does no I/O and never launches a
/// browser. The user must press Enter or click the explicitly labeled row.
pub(super) fn pasted(query: &str) -> Option<Link> {
    let (scheme, _) = query.split_once("://")?;
    if scheme.is_empty() || query.chars().any(|c| c.is_control() || c == '\\') {
        return None;
    }
    let mut url = Url::parse(query).ok()?;
    if !url.username().is_empty() || url.password().is_some() {
        return None;
    }
    match url.scheme() {
        "https" | "http" if url.host_str().is_some() && !query.contains(' ') => {
            Some(Link::Browser(url.to_string()))
        }
        "file" if url.host_str().is_none() && url.query().is_none() => {
            let at = if let Some(fragment) = url.fragment() {
                let text = fragment.strip_prefix('L').unwrap_or(fragment);
                let mut parts = text.split([',', ':']);
                let line = parts.next()?.parse::<usize>().ok()?.saturating_sub(1);
                let col = parts
                    .next()
                    .unwrap_or("1")
                    .parse::<usize>()
                    .ok()?
                    .saturating_sub(1);
                if parts.next().is_some() {
                    return None;
                }
                Some((line, col))
            } else {
                None
            };
            url.set_fragment(None);
            let path = url.to_file_path().ok()?;
            if !path.is_absolute() || path.to_string_lossy().contains('\0') {
                return None;
            }
            #[cfg(windows)]
            if !matches!(path.components().next(), Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_)))
            {
                return None;
            }
            Some(Link::File(path, at))
        }
        _ => None,
    }
}

/// Keep the thumb on the outside of the row instead of covering the
/// configure-keybinding button. The scroll area handles touch and wheel input.
pub(super) fn scroll_thumb(ui: &mut Ui, mut out: ScrollAreaOutput<()>) {
    let area = out.inner_rect;
    let overflow = out.content_size.y - area.height();
    if overflow <= 0.0 || area.height() < 16.0 {
        return;
    }
    let track = Rect::from_min_size(pos2(area.right() - 2., area.top()), vec2(8., area.height()));
    let extent = (area.height() * area.height() / out.content_size.y)
        .round()
        .clamp(20.0f32.min(track.height()), track.height());
    let travel = track.height() - extent;
    if travel <= 0. {
        return;
    }
    let thumb_top =
        track.top() + (out.state.offset.y.clamp(0., overflow) * travel / overflow).round();
    let mut thumb = Rect::from_min_size(pos2(track.left(), thumb_top), vec2(track.width(), extent));
    let grab_id = out.id.with("picker-grab");
    let r = ui.interact(track, grab_id, Sense::click_and_drag());
    let drag = r.is_pointer_button_down_on() || r.dragged();
    if (drag || r.clicked())
        && let Some(point) = r.interact_pointer_pos()
    {
        let start = ui.input(|i| i.pointer.press_origin()).unwrap_or(point);
        let grab = ui.ctx().data_mut(|d| {
            *d.get_temp_mut_or_insert_with(grab_id, || {
                if thumb.contains(start) {
                    start.y - thumb_top
                } else {
                    extent * 0.5
                }
            })
        });
        let y = (point.y - track.top() - grab).clamp(0., travel);
        out.state.offset.y = y * overflow / travel;
        out.state.store(ui.ctx(), out.id);
        thumb = thumb.translate(vec2(0., track.top() + y - thumb_top));
        ui.ctx().request_repaint();
    } else {
        ui.ctx().data_mut(|d| d.remove::<f32>(grab_id));
    }
    let ink = if drag || r.hovered() {
        colors().scrollbar_hover
    } else {
        colors().scrollbar
    };
    ui.painter().rect_filled(thumb, 4, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quick_open_accepts_browser_and_local_links_only() {
        let url = "https://example.org:8080/a?b=c#section";
        assert_eq!(pasted(url), Some(Link::Browser(url.to_owned())));
        for q in [
            "other text",
            "command://task",
            "https://me@example.com/",
            "file://server/path",
            "file:///tmp/%00",
            "http://example.org/\n",
            "https://example.org/a b",
            "file:///tmp/a#2,8,7",
            "data://example.org/",
        ] {
            assert_eq!(pasted(q), None, "{q}");
        }
        let q = if cfg!(windows) {
            "file:///C:/code/a%20b.rs#L11,4"
        } else {
            "file:///code/a%20b.rs#L11,4"
        };
        let Some(Link::File(path, Some((10, 3)))) = pasted(q) else {
            panic!("missing local path");
        };
        assert_eq!(path.file_name().unwrap(), "a b.rs");
    }
}
