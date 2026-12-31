use super::*;

pub(super) fn paths_match(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        fileops::same_path_ignore_case(a, b)
    } else {
        a == b
    }
}

// The selected path can change before the new image is visible.
pub(super) fn ready_file_path<'a>(
    target: Option<&Path>,
    displayed: Option<&'a Path>,
) -> Option<&'a Path> {
    displayed.filter(|path| Some(*path) == target)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_actions_require_the_selected_image_to_be_visible() {
        let a = Some(Path::new("a.jpg"));
        let b = Some(Path::new("b.jpg"));
        assert_eq!(ready_file_path(a, None), None);
        assert_eq!(ready_file_path(b, a), None);
        assert_eq!(ready_file_path(None, a), None);
        assert_eq!(ready_file_path(b, b), b);
    }
}
