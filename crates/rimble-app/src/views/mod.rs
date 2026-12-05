//! Top-level layout: project tabs, the active project's tree and tabs as rounded
//! islands, and a breadcrumb / message bar at the bottom.

mod tree;
mod update_bar;

pub use update_bar::update_bar;

use eframe::egui::{self, Align2, Key, Margin, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, TextStyle, pos2, vec2};
use rimble_core::history::QueryHistory;
use rimble_core::model::Project;
use uuid::Uuid;

use crate::actions::Action;
use crate::icons::{self, Icon};
use crate::state::{NodeKey, Notice, ProjectView, State};
use crate::tabs::Tab;
use crate::theme::{self, ROW_HEIGHT, palette};
use crate::update::{Status, Updater};

const TREE_DEFAULT_WIDTH: f32 = 300.0;
const PROJECT_BAR_HEIGHT: f32 = 30.0;
const MAX_TAB_TITLE_CHARS: usize = 32;

pub fn project_bar(ui: &mut egui::Ui, state: &State, actions: &mut Vec<Action>) {
    let frame = egui::Frame::new().fill(palette(ui).backdrop).inner_margin(Margin { left: 10, right: 10, top: 6, bottom: 0 });
    egui::Panel::top("projects").frame(frame).show_separator_line(false).show(ui, |ui| {
        ui.horizontal(|ui| {
            let projects = &state.workspace.projects;
            let plus_width = 34.0;
            let width = ((ui.available_width() - plus_width) / projects.len().max(1) as f32).max(80.0);
            for p in projects {
                let active = state.active_project == Some(p.id);
                let r = project_segment(ui, &p.name, active, width);
                if r.clicked() {
                    actions.push(Action::SelectProject(p.id));
                }
                r.context_menu(|ui| {
                    if ui.button("名前を変更…").clicked() {
                        actions.push(Action::RenameProject(p.id));
                        ui.close();
                    }
                    if ui.button("削除…").clicked() {
                        actions.push(Action::ConfirmDeleteProject(p.id));
                        ui.close();
                    }
                });
            }
            if icons::button(ui, Icon::Plus, "新しいプロジェクト", true).clicked() {
                actions.push(Action::NewProject);
            }
        });
    });
}

fn project_segment(ui: &mut egui::Ui, name: &str, active: bool, width: f32) -> egui::Response {
    let pal = palette(ui);
    let (rect, response) = ui.allocate_exact_size(vec2(width, PROJECT_BAR_HEIGHT), Sense::click());
    let fill = if active {
        Some(pal.island)
    } else if response.hovered() {
        Some(pal.row_hover)
    } else {
        None
    };
    if let Some(fill) = fill {
        ui.painter().rect_filled(rect, 8.0, fill);
    }
    let color = if active { pal.text } else { pal.weak };
    let font = TextStyle::Body.resolve(ui.style());
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, name, font, color);
    response
}

pub fn project(ui: &mut egui::Ui, state: &mut State, project_id: Uuid, actions: &mut Vec<Action>) {
    let Some(project) = state.project(project_id).cloned() else { return };
    let crumbs = breadcrumb(&project, state.views.get(&project_id));
    status_bar(ui, &crumbs, &mut state.notice, &state.updater, actions);

    let State { views, history, .. } = state;
    let view = views.entry(project_id).or_default();
    let island = theme::island(ui);
    egui::Panel::left(("tree", project_id))
        .resizable(true)
        .default_size(TREE_DEFAULT_WIDTH)
        .frame(island)
        .show_separator_line(false)
        .show(ui, |ui| {
            tree::show(ui, &project, &mut view.tree, actions);
        });
    egui::CentralPanel::default().frame(island).show(ui, |ui| {
        tabs_area(ui, &project, view, history, actions);
    });
}

fn status_bar(ui: &mut egui::Ui, crumbs: &[String], notice: &mut Option<Notice>, updater: &Updater, actions: &mut Vec<Action>) {
    let pal = palette(ui);
    let frame = egui::Frame::new().fill(pal.backdrop).inner_margin(Margin { left: 12, right: 12, top: 2, bottom: 5 });
    egui::Panel::bottom("status").frame(frame).show_separator_line(false).show(ui, |ui| {
        ui.horizontal(|ui| {
            for (i, crumb) in crumbs.iter().enumerate() {
                if i > 0 {
                    ui.label(RichText::new("›").color(pal.weak));
                }
                let text = RichText::new(crumb).color(if i + 1 == crumbs.len() { pal.text } else { pal.weak });
                ui.label(text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                version_label(ui, updater, actions);
                let Some(n) = notice.clone() else { return };
                if ui.add(egui::Button::new(RichText::new("×").color(pal.weak)).frame(false)).on_hover_text("閉じる").clicked() {
                    *notice = None;
                }
                let color = if n.is_error { pal.error } else { pal.success };
                ui.add(egui::Label::new(RichText::new(&n.text).color(color)).truncate()).on_hover_text(&n.text);
            });
        });
    });
}

/// "v0.1.0" at the right end of the status bar; clicking checks for updates.
fn version_label(ui: &mut egui::Ui, updater: &Updater, actions: &mut Vec<Action>) {
    if matches!(updater.status, Status::Checking { manual: true }) {
        ui.spinner();
        return;
    }
    let text = RichText::new(format!("v{}", Updater::version())).color(palette(ui).weak);
    if ui.add(egui::Button::new(text).frame(false)).on_hover_text("アップデートを確認").clicked() {
        actions.push(Action::CheckForUpdates { manual: true });
    }
}

/// Where the user is: from the active tab, else the tree selection.
fn breadcrumb(project: &Project, view: Option<&ProjectView>) -> Vec<String> {
    let conn_name = |id: Uuid| project.connections.iter().find(|c| c.id == id).map(|c| c.display_name()).unwrap_or_default();
    let mut crumbs = vec![project.name.clone()];
    let Some(view) = view else { return crumbs };
    let active = view.active_tab.and_then(|id| view.tabs.iter().find(|t| t.id() == id));
    match active {
        Some(Tab::Table(t)) => {
            crumbs.extend([conn_name(t.connection), t.database.clone(), "テーブル".to_owned(), t.table.name.clone()]);
        }
        Some(Tab::Query(q)) => {
            crumbs.push(conn_name(q.connection));
            crumbs.extend(q.database.clone());
            crumbs.push("クエリ".to_owned());
        }
        Some(Tab::Design(d)) => {
            crumbs.extend([conn_name(d.connection), d.database.clone(), "テーブル".to_owned(), d.title()]);
        }
        None => match &view.tree.selected {
            Some(NodeKey::Connection(c)) => crumbs.push(conn_name(*c)),
            Some(NodeKey::Database(c, db)) => crumbs.extend([conn_name(*c), db.clone()]),
            Some(NodeKey::Tables(c, db)) => crumbs.extend([conn_name(*c), db.clone(), "テーブル".to_owned()]),
            Some(NodeKey::Table(c, db, t)) => crumbs.extend([conn_name(*c), db.clone(), "テーブル".to_owned(), t.name.clone()]),
            None => {}
        },
    }
    crumbs
}

fn tabs_area(ui: &mut egui::Ui, project: &Project, view: &mut ProjectView, history: &QueryHistory, actions: &mut Vec<Action>) {
    let pid = project.id;
    if view.tabs.is_empty() {
        empty_hint(ui);
        return;
    }
    if let Some(active) = view.active_tab
        && ui.input_mut(|i| i.consume_key(Modifiers::COMMAND, Key::W))
    {
        actions.push(Action::CloseTab { project: pid, tab: active, force: false });
    }
    tab_bar(ui, pid, view, actions);
    ui.add_space(2.0);

    let Some(active) = view.active_tab else { return };
    let Some(tab) = view.tabs.iter().find(|t| t.id() == active) else { return };
    let connection = project.connections.iter().find(|c| c.id == tab.connection());
    let Some(dialect) = connection.map(|c| c.kind.dialect()) else { return };
    let databases = view.tree.database_names(tab.connection());
    let tables = match tab {
        Tab::Design(d) => view.tree.table_names(d.connection, &d.database),
        _ => Vec::new(),
    };
    let Some(tab) = view.tab_mut(active) else { return };
    let tab_actions = match tab {
        Tab::Table(t) => t.ui(ui, pid, dialect),
        Tab::Query(q) => q.ui(ui, pid, dialect, &databases, history),
        Tab::Design(d) => d.ui(ui, pid, dialect, &tables),
    };
    actions.extend(tab_actions);
}

fn empty_hint(ui: &mut egui::Ui) {
    let pal = palette(ui);
    ui.centered_and_justified(|ui| {
        ui.label(
            RichText::new("左のツリーでテーブルをダブルクリックするか、\n接続を右クリックして「新しいクエリ」を選んでください")
                .color(pal.weak),
        );
    });
}

fn tab_bar(ui: &mut egui::Ui, pid: Uuid, view: &ProjectView, actions: &mut Vec<Action>) {
    egui::ScrollArea::horizontal().id_salt(("tab-bar", pid)).show(ui, |ui| {
        ui.horizontal(|ui| {
            for tab in &view.tabs {
                let id = tab.id();
                let icon = match tab {
                    Tab::Table(_) => Icon::Table,
                    Tab::Query(_) => Icon::Query,
                    Tab::Design(_) => Icon::Column,
                };
                let (clicked, closed) = tab_chip(ui, icon, &tab.title(), view.active_tab == Some(id), tab.has_unsaved_changes());
                if clicked {
                    actions.push(Action::SelectTab { project: pid, tab: id });
                }
                if closed {
                    actions.push(Action::CloseTab { project: pid, tab: id, force: false });
                }
            }
        });
    });
}

/// Returns (selected, close requested).
fn tab_chip(ui: &mut egui::Ui, icon: Icon, title: &str, active: bool, unsaved: bool) -> (bool, bool) {
    let pal = palette(ui);
    let font = TextStyle::Body.resolve(ui.style());
    let shown: String = if title.chars().count() > MAX_TAB_TITLE_CHARS {
        title.chars().take(MAX_TAB_TITLE_CHARS).chain(['…']).collect()
    } else {
        title.to_owned()
    };
    let galley = ui.painter().layout_no_wrap(shown, font, pal.text);
    let width = 10.0 + 18.0 + 6.0 + galley.size().x + 6.0 + 18.0 + 6.0;
    let (rect, response) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT + 4.0), Sense::click());
    let painter = ui.painter();
    if active {
        painter.rect_filled(rect, 7.0, pal.selection.gamma_multiply(0.55));
        painter.rect_stroke(rect, 7.0, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
    } else if response.hovered() {
        painter.rect_filled(rect, 7.0, pal.row_hover);
    }
    let icon_rect = Rect::from_min_size(pos2(rect.left() + 10.0, rect.top()), vec2(18.0, rect.height()));
    icons::paint(painter, icon_rect, icon, if active { pal.text } else { pal.icon_table });
    let text_pos = pos2(icon_rect.right() + 6.0, rect.center().y - galley.size().y / 2.0);
    let text_right = text_pos.x + galley.size().x;
    painter.galley(text_pos, galley, if active { pal.text } else { pal.weak });

    let close_rect = Rect::from_center_size(pos2(text_right + 15.0, rect.center().y), vec2(18.0, 18.0));
    let close = ui.interact(close_rect, response.id.with("close"), Sense::click());
    let hovering_close = close.hovered();
    if hovering_close {
        ui.painter().rect_filled(close_rect, 4.0, pal.hover);
    }
    if unsaved && !hovering_close && !response.hovered() {
        ui.painter().circle_filled(close_rect.center(), 3.5, pal.accent);
    } else {
        icons::paint(ui.painter(), close_rect.shrink(4.0), Icon::Close, pal.weak);
    }
    let closed = close.clicked() || response.middle_clicked();
    let close = close.on_hover_text("閉じる（⌘W）");
    (response.clicked() && !close.clicked(), closed)
}
