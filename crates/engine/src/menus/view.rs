use super::{labels, Menu, Row, Screen, StringId, Text};
use crate::graphics::{alpha, fit_text, rgb, text_width, DrawList, Rect};
use alloc::{format, string::String};

#[derive(Clone, Copy, Debug)]
pub struct Theme {
    pub background: u32,
    pub panel: u32,
    pub surface: u32,
    pub accent: u32,
    pub text: u32,
    pub muted: u32,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            background: alpha(rgb(0x060d17), 148),
            panel: rgb(0x111e2c),
            surface: rgb(0x1c2e40),
            accent: rgb(0x78eace),
            text: rgb(0xf4fafb),
            muted: rgb(0xb7c7d3),
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MenuCopy {
    pub title: Text,
    pub subtitle: Text,
    pub results: Text,
}

impl Menu {
    /// Overlay the active menu. The results summary comes from the game.
    #[allow(clippy::too_many_arguments)]
    pub fn draw(
        &self,
        draw: &mut DrawList<'_, '_>,
        width: i32,
        height: i32,
        theme: &Theme,
        copy: &MenuCopy,
        can_continue: bool,
        outcome: &str,
    ) {
        let count = self.row_count(can_continue);
        if count == 0 || width < 96 || height < 84 {
            return;
        }

        let locale = self.locale();
        let title = match self.screen {
            Screen::Title => copy.title.in_locale(locale),
            Screen::Paused => locale.text(StringId::Paused),
            Screen::Settings => locale.text(StringId::Settings),
            Screen::Rebind => locale.text(StringId::Controls),
            Screen::Results => copy.results.in_locale(locale),
            Screen::Playing => unreachable!("gameplay has no panel"),
        };
        let detail = match self.screen {
            Screen::Title => copy.subtitle.in_locale(locale),
            Screen::Results => outcome,
            _ => "",
        };
        let focus = self.focus.min(count - 1);
        let label_size = self.text_size(width, height);
        let title_size = label_size + 1;
        let margin = (width.min(height * 2) / 36).clamp(6, 26);
        let available_w = width - margin * 2;
        let available_h = height - margin * 2;
        let panel_w = ((width * 3 / 5).max(310) + (label_size - 1) * 28).min(available_w);
        let pad = (panel_w / 22).clamp(8, 24);
        let inner_w = panel_w - pad * 2;
        let row_h = 10 * label_size + 9;
        let gap = (label_size + 2).max(4);
        let footer_size = label_size.min(3);
        let footer_h = footer_size * 9 + gap * 2;
        let max_header = available_h - row_h - footer_h;
        let show_detail =
            !detail.is_empty() && max_header >= 12 * title_size + 9 * label_size + gap * 3;
        let header_h =
            (11 * title_size + gap * 3 + i32::from(show_detail) * (9 * label_size + gap))
                .min(max_header);
        let visible = ((available_h - header_h - footer_h + gap) / (row_h + gap)).max(1) as usize;
        let visible = visible.min(count);
        let first = focus.saturating_sub(visible - 1);
        let rows_h = visible as i32 * (row_h + gap) - gap;
        let panel_h = header_h + rows_h + footer_h;
        let x = (width - panel_w) / 2;
        let y = (height - panel_h) / 2;
        let left = x + pad;
        let rows_y = y + header_h;
        let footer_y = rows_y + rows_h;
        if header_h < 8 || panel_h > height {
            return;
        }

        draw.fill(0, 0, width, height, theme.background);
        draw.fill(x + 3, y + 5, panel_w, panel_h, alpha(rgb(0x000000), 100));
        draw.fill(x, y, panel_w, panel_h, theme.panel);
        draw.fill(x, y, panel_w, 2, theme.accent);
        fit_line(
            draw,
            left,
            y + gap + 2,
            inner_w,
            title_size,
            title,
            theme.text,
        );
        if show_detail {
            fit_line(
                draw,
                left,
                y + 11 * title_size + gap + 2,
                inner_w,
                label_size,
                detail,
                theme.muted,
            );
        }

        for offset in 0..visible {
            let index = first + offset;
            let row = self.row(index, can_continue);
            let rect = Rect::new(left, rows_y + offset as i32 * (row_h + gap), inner_w, row_h);
            let label = self.row_label(row);
            let value = self.row_value(row);
            paint_row(
                draw,
                rect,
                label_size,
                theme,
                label,
                value.as_deref(),
                index == focus,
            );
        }

        let hint = if self.capturing {
            if self.conflict {
                StringId::Conflict
            } else {
                StringId::Capture
            }
        } else if matches!(
            self.row(focus, can_continue),
            Row::Music | Row::Effects | Row::TextSize | Row::Language | Row::RenderResolution
        ) {
            StringId::Adjust
        } else {
            StringId::Navigate
        };
        let hint_color = if self.capturing {
            theme.accent
        } else {
            theme.muted
        };
        let hint_width = if visible < count {
            inner_w - 42
        } else {
            inner_w
        };
        fit_line(
            draw,
            left,
            footer_y + gap + 2,
            hint_width,
            footer_size,
            locale.text(hint),
            hint_color,
        );
        if visible < count {
            let position = format!("{}/{}", focus + 1, count);
            let size = footer_size.min(2);
            draw.text(
                left + inner_w - text_width(&position, size),
                footer_y + gap + 2,
                size,
                &position,
                theme.muted,
            );
        }
    }

    /// Display a localized visual cue for an important sound or game event.
    pub fn draw_cue(
        &self,
        draw: &mut DrawList<'_, '_>,
        width: i32,
        height: i32,
        theme: &Theme,
        cue: Text,
    ) {
        if self.screen != Screen::Playing || width < 96 || height < 44 {
            return;
        }
        let size = self.text_size(width, height);
        let cue = cue.in_locale(self.locale());
        let margin = (width.min(height * 2) / 36).clamp(6, 26);
        let limit = width - margin * 2 - 22;
        let size = fit_size(cue, size, limit);
        let cue = fit_text(cue, size, limit);
        let panel_w = text_width(cue, size) + 22;
        let panel_h = size * 10 + 10;
        let x = (width - panel_w) / 2;
        let y = height - panel_h - margin;
        draw.fill(x, y, panel_w, panel_h, theme.panel);
        draw.fill(x, y, 3, panel_h, theme.accent);
        draw.text(x + 11, y + 5, size, cue, theme.text);
    }

    fn text_size(&self, width: i32, height: i32) -> i32 {
        let base = (width.min(height * 2) / 320).clamp(1, 3);
        let scale = self.settings.text_scale.clamp(1., 2.);
        ((base as f32 * scale + 0.5) as i32).max(1)
    }

    fn row_label(&self, row: Row) -> &'static str {
        let locale = self.locale();
        locale.text(match row {
            Row::Start => StringId::Start,
            Row::Continue => StringId::Continue,
            Row::Resume => StringId::Resume,
            Row::Settings => StringId::Settings,
            Row::Retry => StringId::Retry,
            Row::Title => StringId::Title,
            Row::Music => StringId::Music,
            Row::Effects => StringId::Effects,
            Row::TextSize => StringId::TextSize,
            Row::Language => StringId::Language,
            Row::Controls => StringId::Controls,
            Row::RenderResolution => StringId::RenderResolution,
            Row::Binding(index) => return self.bindings[index].label.in_locale(locale),
            Row::Defaults => StringId::Defaults,
            Row::Back => StringId::Back,
        })
    }

    fn row_value(&self, row: Row) -> Option<String> {
        let locale = self.locale();
        let amount = match row {
            Row::Music => self.settings.music_volume,
            Row::Effects => self.settings.effects_volume,
            Row::TextSize => self.settings.text_scale,
            Row::RenderResolution => {
                let (width, height) = self.settings.render_resolution.dimensions();
                return Some(format!("{width}×{height}"));
            }
            Row::Language => return Some(Text::new("English", "한국어").in_locale(locale).into()),
            Row::Binding(index) => {
                return Some(labels::control_name(
                    self.control(self.bindings[index]),
                    locale,
                ))
            }
            _ => return None,
        };
        Some(format!("{}%", (amount * 100. + 0.5) as i32))
    }
}

fn fit_size(text: &str, preferred: i32, width: i32) -> i32 {
    (1..=preferred)
        .rev()
        .find(|size| text_width(text, *size) <= width)
        .unwrap_or(1)
}

fn fit_line(
    draw: &mut DrawList<'_, '_>,
    x: i32,
    y: i32,
    width: i32,
    preferred: i32,
    text: &str,
    color: u32,
) {
    let size = fit_size(text, preferred, width);
    draw.text(x, y, size, fit_text(text, size, width), color);
}

fn paint_row(
    draw: &mut DrawList<'_, '_>,
    rect: Rect,
    size: i32,
    theme: &Theme,
    label: &str,
    value: Option<&str>,
    focused: bool,
) {
    draw.rect(rect, theme.surface);
    if focused {
        draw.fill(rect.x, rect.y, rect.w, 1, theme.accent);
        draw.fill(rect.x, rect.y + rect.h - 1, rect.w, 1, theme.accent);
        draw.fill(rect.x, rect.y, 3, rect.h, theme.accent);
        draw.fill(rect.x + rect.w - 1, rect.y, 1, rect.h, theme.accent);
        let arrow_y = rect.y + rect.h / 2;
        draw.fill(rect.x + 7, arrow_y - 3, 2, 7, theme.accent);
        draw.fill(rect.x + 9, arrow_y - 2, 2, 5, theme.accent);
        draw.fill(rect.x + 11, arrow_y - 1, 2, 3, theme.accent);
    }
    let label_x = rect.x + 18;
    let content_w = (rect.w - 28).max(1);
    let mut label_w = content_w;
    if let Some(value) = value {
        let limit = content_w * 2 / 5;
        let value_size = fit_size(value, size, limit);
        let value = fit_text(value, value_size, limit);
        let value_w = text_width(value, value_size);
        label_w -= value_w + 6;
        draw.text(
            label_x + content_w - value_w,
            rect.y + (rect.h - 9 * value_size) / 2,
            value_size,
            value,
            if focused { theme.accent } else { theme.muted },
        );
    }
    let label_size = fit_size(label, size, label_w);
    fit_line(
        draw,
        label_x,
        rect.y + (rect.h - 9 * label_size) / 2,
        label_w,
        label_size,
        label,
        theme.text,
    );
}
