//! Отдельная нижняя панель сервера. Консоль использует существующую VT-сетку;
//! справа только опубликованный снимок метрик выбранного процесса Java.
use eframe::egui::{Align, Align2, Layout, Rect, Sense, Stroke, Ui, pos2};
use msstudio::terminal::ServerMetrics;

use crate::{
    localization::{Key, Localization},
    presentation::{Action, TerminalModel},
    theme::{Palette, metrics},
};

use super::{
    Studio,
    tool_windows::Heading,
    widgets::{color, header_divider, section, text, text_width},
};

/// Нормально консоль 65%, метрики 35%. При достаточной ширине не отдаём
/// консоль целиком надписям метрик; при сжатии обе области остаются внутри pane.
fn split(rect: Rect) -> (Rect, Rect) {
    let width = rect.width().max(0.);
    let left = if width >= 360. {
        (width * 0.65).clamp(220., width - 140.)
    } else {
        width * 0.65
    };
    let boundary = rect.left() + left;
    (rect.with_max_x(boundary), rect.with_min_x(boundary))
}

fn values(metrics: Option<ServerMetrics>, language: Localization) -> [String; 3] {
    let missing = || language.text(Key::ServerMetricsUnavailable).to_owned();
    let ram = metrics
        .and_then(|sample| sample.resident_bytes)
        .map_or_else(missing, |bytes| {
            language
                .text(Key::ServerMetricsRamValue)
                .replace("{value}", &format!("{:.1}", bytes as f64 / (1024. * 1024.)))
        });
    let cpu = metrics
        .and_then(|sample| sample.cpu_percent)
        .filter(|value| value.is_finite() && *value >= 0.)
        .map_or_else(missing, |percent| {
            language
                .text(Key::ServerMetricsCpuValue)
                .replace("{value}", &format!("{percent:.1}"))
        });
    let uptime = metrics.map_or_else(missing, |sample| {
        let seconds = sample.uptime.as_secs();
        format!(
            "{:02}:{:02}:{:02}",
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )
    });
    [ram, cpu, uptime]
}

fn draw_metrics(
    ui: &mut Ui,
    rect: Rect,
    sample: Option<ServerMetrics>,
    language: Localization,
    palette: &Palette,
    model: &TerminalModel,
    actions: &mut Vec<Action>,
) {
    if !rect.is_positive() {
        return;
    }
    let child = section(ui, "server-metrics", rect, Layout::top_down(Align::Min));
    let response = child.interact(
        rect,
        child.make_persistent_id("metrics-focus"),
        Sense::click(),
    );
    if response.clicked() && !model.active {
        actions.push(model.focus_action);
    }
    let labels = [
        Key::ServerMetricsRam,
        Key::ServerMetricsCpu,
        Key::ServerMetricsUptime,
    ];
    let hints = [
        Key::ServerMetricsRamHint,
        Key::ServerMetricsCpuHint,
        Key::ServerMetricsUptimeHint,
    ];
    let values = values(sample, language);
    let inset = (rect.width() * 0.12).min(12.);
    let content = rect.shrink2(eframe::egui::vec2(inset, 7.));
    let painter = child.painter().with_clip_rect(rect);
    // В узкой полосе значения под названиями, не перекрывают соседнюю
    // консоль. Высота ограничивается фактическим pane, скролл не нужен.
    let stacked = labels.iter().zip(values.iter()).any(|(label, value)| {
        text_width(&painter, language.text(*label), metrics::BODY_SIZE)
            + text_width(&painter, value, metrics::BODY_SIZE)
            + 12.
            > content.width()
    });
    let row_height = if stacked { 43. } else { 28. };
    for (index, ((label, hint), value)) in labels.into_iter().zip(hints).zip(values).enumerate() {
        let top = content.top() + index as f32 * row_height;
        let row = Rect::from_min_max(
            pos2(content.left(), top),
            pos2(content.right(), top + row_height),
        )
        .intersect(content);
        if !row.is_positive() {
            break;
        }
        child
            .interact(
                row,
                child.make_persistent_id(("metric", index)),
                Sense::hover(),
            )
            .on_hover_text(language.text(hint));
        if stacked {
            text(
                &painter,
                pos2(row.left(), top + 8.),
                Align2::LEFT_CENTER,
                language.text(label),
                metrics::BODY_SIZE - 1.,
                palette.muted,
            );
            text(
                &painter,
                pos2(row.left(), top + 25.),
                Align2::LEFT_CENTER,
                &value,
                metrics::BODY_SIZE,
                palette.primary,
            );
        } else {
            text(
                &painter,
                row.left_center(),
                Align2::LEFT_CENTER,
                language.text(label),
                metrics::BODY_SIZE,
                palette.muted,
            );
            text(
                &painter,
                row.right_center(),
                Align2::RIGHT_CENTER,
                &value,
                metrics::BODY_SIZE,
                palette.primary,
            );
        }
    }
}

impl Studio {
    pub(super) fn server_panel(
        &self,
        ui: &mut Ui,
        rect: Rect,
        model: &TerminalModel,
        actions: &mut Vec<Action>,
    ) {
        let mut ui = section(ui, "server-pane", rect, Layout::top_down(Align::Min));
        let heading = self.tool_window_heading(
            &mut ui,
            rect,
            Heading {
                title: self.localization.text(model.title),
                hide: model.hide,
                focus: model.focus_action,
                maximize: model.maximize_action,
                active: model.active,
                title_width: Some(metrics::TERMINAL_CAPTION_WIDTH),
            },
            actions,
        );
        let (console_heading, metrics_heading) = split(heading);
        self.terminal.header(
            &mut ui,
            console_heading,
            model.active,
            self.localization,
            self.palette,
        );
        let heading_clip =
            metrics_heading.with_max_x((metrics_heading.right() - 42.).max(metrics_heading.left()));
        let painter = ui.painter().with_clip_rect(heading_clip);
        text(
            &painter,
            metrics_heading.left_center() + eframe::egui::vec2(12., 0.),
            Align2::LEFT_CENTER,
            self.localization.text(Key::ServerMetricsTitle),
            metrics::BODY_SIZE,
            self.palette.muted,
        );
        header_divider(&ui, heading, self.palette);
        let (console, metrics_rect) = split(rect.with_min_y(heading.bottom()));
        self.terminal.draw(
            &mut ui,
            console,
            model,
            self.localization,
            self.palette,
            actions,
        );
        if metrics_rect.is_positive() {
            ui.painter().line_segment(
                [metrics_rect.left_top(), metrics_rect.left_bottom()],
                Stroke::new(1., color(self.palette.header_divider)),
            );
        }
        draw_metrics(
            &mut ui,
            metrics_rect,
            self.terminal.metrics(),
            self.localization,
            self.palette,
            model,
            actions,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn server_split_keeps_sixty_five_percent_and_clips_narrow_pane() {
        for width in [0., 1., 95., 350., 1000.] {
            let rect = Rect::from_min_size(pos2(10., 20.), eframe::egui::vec2(width, 70.));
            let (console, metrics) = split(rect);
            assert_eq!(console.right(), metrics.left());
            assert_eq!(console.union(metrics), rect);
            assert!(console.width() >= 0. && metrics.width() >= 0.);
        }
        let rect = Rect::from_min_size(pos2(0., 0.), eframe::egui::vec2(1000., 200.));
        let (console, metrics) = split(rect);
        assert_eq!(console.width(), 650.);
        assert_eq!(metrics.width(), 350.);
    }

    #[test]
    fn server_metrics_do_not_invent_zero_or_cap_cpu_at_one_core() {
        let language = Localization::russian();
        assert_eq!(values(None, language), ["—", "—", "—"]);
        let sample = ServerMetrics {
            cpu_percent: Some(215.5),
            resident_bytes: Some(64 * 1024 * 1024),
            uptime: std::time::Duration::from_secs(90_061),
        };
        let result = values(Some(sample), language);
        assert_eq!(result, ["64.0 МиБ", "215.5 %", "25:01:01"]);
        assert_eq!(
            values(
                Some(ServerMetrics {
                    cpu_percent: None,
                    resident_bytes: None,
                    ..sample
                }),
                language
            ),
            ["—", "—", "25:01:01"]
        );
    }
}
