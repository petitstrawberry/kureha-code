//! Small controls the workbench repeats. Colors come from the palette that
//! the window gets from the theme.
use super::*;

/// A header button with only an icon: `name` is its tooltip, with `keys`
/// behind it, and what assistive technology calls it.
pub(super) fn icon_button<A: Fn() + 'static>(
    icon: Icon,
    name: &str,
    keys: &str,
    enabled: bool,
    action: A,
) -> impl View + Clone + use<A> {
    let help = if keys.is_empty() {
        name.to_string()
    } else {
        format!("{name} ({})", platform_keys(keys))
    };
    Button::icon_only(icon)
        .header_style()
        .icon_size(IconSize::Pixels(if icon == Icon::X { 14 } else { 16 }))
        .padding(5.0)
        .enabled(enabled)
        .on_click(action)
        .accessibility_label(name)
        .help(help)
}

/// A header button for an option that is on or off, such as "match case".
pub(super) fn option_button<A: Fn() + 'static>(
    label: &str,
    name: &str,
    on: bool,
    color: Color,
    action: A,
) -> impl View + Clone + use<A> {
    Button::new(label)
        .header_style()
        .font_size(12.0)
        .padding(5.0)
        .background_color(if on { color } else { Color::TRANSPARENT })
        .on_click(action)
        .accessibility_label(name)
        .accessibility_value(if on { "On" } else { "Off" })
        .help(name)
}

/// `Ctrl+` shortcuts use Command on macOS.
pub(super) fn platform_keys(keys: &str) -> String {
    if cfg!(target_os = "macos") {
        keys.replacen("Ctrl+", "Cmd+", 1)
    } else {
        keys.into()
    }
}

/// A text field with the theme's accent on its focus ring. ScarletUI's own
/// ring on glass is always scarlet, which is why this is not a `SearchField`.
pub(super) fn text_field(text: State<String>, theme: &kureha_code::theme::Theme) -> TextField {
    TextField::new(text)
        .material(theme.input_material())
        .focused_border_color(SystemColor::Primary)
}
