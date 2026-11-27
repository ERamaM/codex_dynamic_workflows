use crate::{RunModel, theme};
use ratatui::{
    Frame,
    layout::Rect,
    widgets::{Block, Borders, Paragraph, Wrap},
};

pub(crate) fn can_read(width: u16, body_height: u16, summary: &str) -> bool {
    if width < 24 || body_height < 7 {
        return false;
    }
    let banner = (body_height / 2).clamp(4, 7);
    // Reserve space for the action line, including its wrap on compact panels.
    let actions = if width >= 54 { 1 } else { 2 };
    super::wrap_text(&theme::safe(summary), width.saturating_sub(2)).len()
        <= usize::from(banner.saturating_sub(2 + actions))
}

pub(super) fn render(frame: &mut Frame<'_>, area: Rect, model: &RunModel, read_only: bool) -> Rect {
    let Some(approval) = model
        .approvals
        .values()
        .next()
        .filter(|_| !read_only && area.height >= 7)
    else {
        return area;
    };
    let height = (area.height / 2).clamp(4, 7);
    let banner = Rect::new(area.x, area.y, area.width, height);
    let actions = if !can_read(area.width, area.height, &approval.summary) {
        "a review full command · d deny"
    } else if approval.allow_for_agent {
        "a approve once · A approve for agent · d deny"
    } else {
        "a approve once · d deny"
    };
    let summary = theme::safe(&approval.summary);
    let title = theme::line(&format!(
        "Approval · {} · {}",
        approval.agent, approval.kind
    ));
    frame.render_widget(
        Paragraph::new(format!("{actions}\n{summary}"))
            .block(Block::default().borders(Borders::ALL).title(title))
            .wrap(Wrap { trim: false }),
        banner,
    );
    Rect::new(area.x, area.y + height, area.width, area.height - height)
}

pub(crate) fn lines(
    model: &RunModel,
    request: &str,
    width: u16,
) -> Vec<ratatui::text::Line<'static>> {
    let Some(approval) = model.approvals.get(request) else {
        return vec![ratatui::text::Line::raw("This approval has been resolved.")];
    };
    super::wrap_text(&theme::safe(&approval.summary), width)
}

pub(super) fn inspect(
    frame: &mut Frame<'_>,
    area: Rect,
    state: &super::RenderState<'_>,
    model: &RunModel,
    request: &str,
) {
    let title = match model.approvals.get(request) {
        Some(approval) if approval.allow_for_agent => "Approval · a once · A for agent · d deny",
        Some(_) => "Approval · a once · d deny",
        None => "Approval",
    };
    super::text_view(
        frame,
        area,
        state,
        title.into(),
        &lines(model, request, area.width.saturating_sub(2)),
        None,
    );
}
