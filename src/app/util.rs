use super::*;

pub(super) fn paths_match(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        fileops::same_path_ignore_case(a, b)
    } else {
        a == b
    }
}

pub(super) fn displayed_matches_target(displayed: &Path, target: Option<&Path>) -> bool {
    target.is_some_and(|target| paths_match(displayed, target))
}

pub(super) fn renamed_target_needs_decode(
    renamed_path: &Path,
    target: Option<&Path>,
    displayed: Option<&Path>,
) -> bool {
    target.is_some_and(|target| paths_match(renamed_path, target))
        && !displayed.is_some_and(|displayed| paths_match(renamed_path, displayed))
}

#[derive(Clone, Copy)]
pub(super) enum DeleteSelection {
    DeletedSelected(Option<usize>),
    Preserve(Option<usize>),
}

pub(super) fn delete_selection_after_removal(
    entries: &[PathBuf],
    removed_index: usize,
    deleted_path: &Path,
    selected_path: Option<&Path>,
) -> DeleteSelection {
    let selected_deleted =
        selected_path.is_some_and(|selected| paths_match(selected, deleted_path));
    let remaining_count = entries.len().saturating_sub(1);
    if selected_deleted {
        let next = if remaining_count == 0 {
            None
        } else {
            Some(removed_index.min(remaining_count - 1))
        };
        return DeleteSelection::DeletedSelected(next);
    }
    let selected_index = selected_path.and_then(|selected| {
        entries
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != removed_index)
            .position(|(_, entry)| paths_match(entry, selected))
    });
    DeleteSelection::Preserve(selected_index)
}

pub(super) fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

pub(super) fn format_label(path: &Path) -> String {
    let Some(extension) = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
    else {
        return "未知".into();
    };
    if let Some(format) =
        formats::all_formats().find(|format| format.extensions.iter().any(|ext| *ext == extension))
    {
        return format.label.to_string();
    }
    extension.to_ascii_uppercase()
}

pub(super) fn format_bytes(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub(super) fn viewport_size(window: &Window) -> SizeF {
    let viewport = window.viewport_size();
    SizeF {
        width: f32::from(viewport.width),
        height: f32::from(viewport.height),
    }
}

pub(super) fn empty_state(
    title: String,
    hint: Option<&str>,
    extra: Option<&str>,
    title_color: u32,
) -> Div {
    let mut element = div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap(px(8.))
        .child(
            svg()
                .path(ICON_IMAGE)
                .size(px(30.))
                .text_color(rgb(palette().text_muted)),
        )
        .child(
            div()
                .pt(px(6.))
                .text_size(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(rgb(title_color))
                .child(title),
        );
    if let Some(hint) = hint {
        element = element.child(
            div()
                .text_size(px(12.5))
                .text_color(rgb(palette().text_secondary))
                .child(hint.to_owned()),
        );
    }
    if let Some(extra) = extra {
        element = element.child(
            div()
                .text_size(px(12.))
                .text_color(rgb(palette().text_muted))
                .child(extra.to_owned()),
        );
    }
    element
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn delete_selection_preserves_a_newer_selection() {
        let entries = vec![
            PathBuf::from("a.png"),
            PathBuf::from("b.png"),
            PathBuf::from("c.png"),
        ];
        assert!(matches!(
            delete_selection_after_removal(
                &entries,
                0,
                Path::new("a.png"),
                Some(Path::new("c.png"))
            ),
            DeleteSelection::Preserve(Some(1))
        ));
    }

    #[test]
    fn delete_selection_advances_when_deleted_item_is_selected() {
        let entries = vec![
            PathBuf::from("a.png"),
            PathBuf::from("b.png"),
            PathBuf::from("c.png"),
        ];
        assert!(matches!(
            delete_selection_after_removal(
                &entries,
                1,
                Path::new("b.png"),
                Some(Path::new("b.png"))
            ),
            DeleteSelection::DeletedSelected(Some(1))
        ));
        assert!(matches!(
            delete_selection_after_removal(
                &entries[..1],
                0,
                Path::new("a.png"),
                Some(Path::new("a.png"))
            ),
            DeleteSelection::DeletedSelected(None)
        ));
    }

    #[test]
    fn pending_external_target_is_preserved_when_another_path_is_deleted() {
        let entries = vec![PathBuf::from("a.png"), PathBuf::from("b.png")];
        assert!(matches!(
            delete_selection_after_removal(
                &entries,
                0,
                Path::new("a.png"),
                Some(Path::new("outside.png"))
            ),
            DeleteSelection::Preserve(None)
        ));
    }

    #[test]
    fn pending_renamed_target_requires_decode_but_displayed_target_does_not() {
        let path = Path::new("new.png");
        assert!(renamed_target_needs_decode(
            path,
            Some(path),
            Some(Path::new("old.png"))
        ));
        assert!(!renamed_target_needs_decode(path, Some(path), Some(path)));
        assert!(!renamed_target_needs_decode(
            path,
            Some(Path::new("other.png")),
            None
        ));
    }

    #[test]
    fn displayed_image_must_match_current_target() {
        assert!(displayed_matches_target(
            Path::new("same.png"),
            Some(Path::new("same.png"))
        ));
        assert!(!displayed_matches_target(
            Path::new("old.png"),
            Some(Path::new("new.png"))
        ));
        assert!(!displayed_matches_target(Path::new("old.png"), None));
    }
}
