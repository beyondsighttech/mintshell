use gtk4::accessible::{Property, Relation, State};
use gtk4::prelude::*;
use gtk4::{Accessible, AccessibleAnnouncementPriority, Label};

/// Sets the accessible label exposed to AT-SPI screen readers (including Linda).
pub fn set_label<W: IsA<Accessible>>(widget: &W, label: &str) {
    widget.update_property(&[Property::Label(label)]);
}

/// Sets the accessible description exposed to AT-SPI screen readers.
pub fn set_description<W: IsA<Accessible>>(widget: &W, description: &str) {
    widget.update_property(&[Property::Description(description)]);
}

/// Clears any accessible description so screen readers do not read extra hints.
pub fn clear_description<W: IsA<Accessible>>(widget: &W) {
    widget.reset_property(gtk4::AccessibleProperty::Description);
}

/// Sets `description` only when `show_hints` is enabled; otherwise clears it.
pub fn set_hint_description<W: IsA<Accessible>>(widget: &W, show_hints: bool, description: &str) {
    if show_hints {
        set_description(widget, description);
    } else {
        clear_description(widget);
    }
}

/// Links a control widget to its visible Label via `LabelledBy`.
pub fn labelled_by<W: IsA<Accessible>>(widget: &W, label: &Label) {
    let accessible = label.upcast_ref::<Accessible>();
    widget.update_relation(&[Relation::LabelledBy(&[accessible])]);
}

/// Links a control widget to a help or status Label via `DescribedBy`.
pub fn described_by<W: IsA<Accessible>>(widget: &W, label: &Label) {
    let accessible = label.upcast_ref::<Accessible>();
    widget.update_relation(&[Relation::DescribedBy(&[accessible])]);
}

/// Updates the pressed/checked/expanded toggle state for assistive technology.
#[allow(dead_code)]
pub fn set_expanded<W: IsA<Accessible>>(widget: &W, expanded: bool) {
    widget.update_state(&[State::Expanded(Some(expanded))]);
}

/// Announces a polite status update via GTK4's AT-SPI announcement API.
pub fn announce_polite<W: IsA<Accessible>>(widget: &W, message: &str) {
    if !message.trim().is_empty() {
        widget.announce(message, AccessibleAnnouncementPriority::Medium);
    }
}

/// Announces an urgent message (such as an error or alert) via GTK4's AT-SPI API.
pub fn announce_assertive<W: IsA<Accessible>>(widget: &W, message: &str) {
    if !message.trim().is_empty() {
        widget.announce(message, AccessibleAnnouncementPriority::High);
    }
}

/// Strips simple Pango/HTML markup tags (`<b>`, `</b>`, `<small>`, etc.) and
/// decodes common XML entities so screen readers never speak raw markup, while
/// leaving literal `<` text like `Temp < 50°C` or `Sync <user@host>` intact.
pub fn strip_markup(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    let bytes = input.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<'
            && let Some(end_rel) = input[i + 1..].find('>')
        {
            let inner = &input[i + 1..i + 1 + end_rel];
            let trimmed = inner.strip_prefix('/').unwrap_or(inner);
            let is_tag = trimmed
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic())
                && !inner.contains('@')
                && !inner.contains('<');
            if is_tag {
                i += end_rel + 2;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    let decoded = out
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#34;", "\"")
        .replace("&#39;", "'")
        .replace("&#x27;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ");

    decoded
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" — ")
}

#[cfg(test)]
mod tests {
    use super::strip_markup;

    #[test]
    fn strips_pango_markup_and_normalizes_lines() {
        let raw = "<b>Input: 100%</b>\n<small>0.00 dB &amp; ready</small>";
        assert_eq!(strip_markup(raw), "Input: 100% — 0.00 dB & ready");
        assert_eq!(strip_markup("Temp < 50 C"), "Temp < 50 C");
        assert_eq!(strip_markup("Sync <user@host>"), "Sync <user@host>");
    }
}
