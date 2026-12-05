//! Left panel: connection → database → "テーブル" folder → tables, loaded on expand.

use eframe::egui::{self, Align2, Color32, FontId, Rect, Sense, Stroke, TextStyle, pos2, vec2};
use rimble_core::model::{ConnectionConfig, Project};
use uuid::Uuid;

use crate::actions::Action;
use crate::icons::{self, Icon};
use crate::state::{DbNode, Loadable, NodeKey, TreeState};
use crate::theme::{ROW_HEIGHT, palette};

const INDENT: f32 = 16.0;
const CHEVRON_WIDTH: f32 = 14.0;

pub fn show(ui: &mut egui::Ui, project: &Project, tree: &mut TreeState, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("データベース").strong());
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if icons::button(ui, Icon::Plus, "接続を追加", true).clicked() {
                actions.push(Action::AddConnection { project: project.id });
            }
        });
    });
    ui.add(egui::TextEdit::singleline(&mut tree.filter).hint_text("テーブルを絞り込み").desired_width(f32::INFINITY));
    ui.add_space(4.0);
    egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
        ui.spacing_mut().item_spacing.y = 0.0;
        if project.connections.is_empty() {
            ui.add_space(8.0);
            ui.weak("接続がまだありません。");
            if ui.button("接続を追加").clicked() {
                actions.push(Action::AddConnection { project: project.id });
            }
        }
        let filter = tree.filter.trim().to_lowercase();
        for conn in &project.connections {
            connection_node(ui, project.id, conn, tree, &filter, actions);
        }
    });
}

/// One tree line.
struct Row<'a> {
    depth: usize,
    expandable: bool,
    expanded: bool,
    icon: Icon,
    icon_color: Color32,
    label: &'a str,
    badge: Option<String>,
    selected: bool,
}

/// Draws a full-width row. Returns its response and whether the chevron was clicked.
fn row(ui: &mut egui::Ui, id: impl std::hash::Hash + std::fmt::Debug, r: Row<'_>) -> (egui::Response, bool) {
    let pal = palette(ui);
    let font = TextStyle::Body.resolve(ui.style());
    let label_galley = ui.painter().layout_no_wrap(r.label.to_owned(), font.clone(), pal.text);
    let indent = r.depth as f32 * INDENT;
    let needed = indent + CHEVRON_WIDTH + 22.0 + label_galley.size().x + 60.0;
    let width = ui.available_width().max(needed);
    let (rect, _) = ui.allocate_exact_size(vec2(width, ROW_HEIGHT), Sense::hover());
    let response = ui.interact(rect, ui.scope_id().with(id), Sense::click());

    let painter = ui.painter();
    let bg = rect.shrink2(vec2(0.0, 1.0));
    if r.selected {
        painter.rect_filled(bg, 6.0, pal.selection);
    } else if response.hovered() {
        painter.rect_filled(bg, 6.0, pal.row_hover);
    }

    let chevron_rect = Rect::from_min_size(pos2(rect.left() + indent, rect.top()), vec2(CHEVRON_WIDTH, ROW_HEIGHT));
    if r.expandable {
        paint_chevron(painter, chevron_rect, r.expanded, pal.weak);
    }
    let icon_rect = Rect::from_min_size(pos2(chevron_rect.right() + 2.0, rect.top()), vec2(18.0, ROW_HEIGHT));
    icons::paint(painter, icon_rect, r.icon, r.icon_color);
    let text_pos = pos2(icon_rect.right() + 5.0, rect.center().y - label_galley.size().y / 2.0);
    let label_width = label_galley.size().x;
    painter.galley(text_pos, label_galley, pal.text);
    if let Some(badge) = r.badge {
        let small = FontId::proportional(font.size - 1.5);
        painter.text(pos2(text_pos.x + label_width + 8.0, rect.center().y), Align2::LEFT_CENTER, badge, small, pal.weak);
    }
    let chevron_clicked = r.expandable
        && response.clicked()
        && response.interact_pointer_pos().is_some_and(|p| chevron_rect.expand(2.0).contains(p));
    (response, chevron_clicked)
}

fn paint_chevron(painter: &egui::Painter, rect: Rect, expanded: bool, color: Color32) {
    let c = rect.center();
    let s = 3.5;
    let points = if expanded {
        vec![pos2(c.x - s, c.y - s / 2.0), pos2(c.x, c.y + s / 2.0), pos2(c.x + s, c.y - s / 2.0)]
    } else {
        vec![pos2(c.x - s / 2.0, c.y - s), pos2(c.x + s / 2.0, c.y), pos2(c.x - s / 2.0, c.y + s)]
    };
    painter.line(points, Stroke::new(1.4, color));
}

/// Expands/collapses on chevron click or double click; selects on click.
fn handle_branch(tree: &mut TreeState, key: &NodeKey, response: &egui::Response, chevron: bool) {
    if chevron || response.double_clicked() {
        tree.toggle(key.clone());
    }
    if response.clicked() {
        tree.selected = Some(key.clone());
    }
}

/// A spinner (empty text), a note, or an error, indented under a node.
fn status_line(ui: &mut egui::Ui, depth: usize, text: &str, is_error: bool) {
    ui.horizontal(|ui| {
        ui.add_space(depth as f32 * INDENT + CHEVRON_WIDTH + 4.0);
        if is_error {
            ui.colored_label(palette(ui).error, text);
        } else if text.is_empty() {
            ui.spinner();
        } else {
            ui.weak(text);
        }
    });
}

fn connection_node(
    ui: &mut egui::Ui,
    project: Uuid,
    conn: &ConnectionConfig,
    tree: &mut TreeState,
    filter: &str,
    actions: &mut Vec<Action>,
) {
    let connection = conn.id;
    let key = NodeKey::Connection(connection);
    let badge = match tree.databases.get(&connection) {
        Some(Loadable::Ready(nodes)) => format!("{} · {} DB", conn.kind.label(), nodes.len()),
        _ => conn.kind.label().to_owned(),
    };
    let name = conn.display_name();
    let pal = palette(ui);
    let (response, chevron) = row(
        ui,
        &key,
        Row {
            depth: 0,
            expandable: true,
            expanded: tree.is_expanded(&key),
            icon: Icon::Connection,
            icon_color: pal.accent,
            label: &name,
            badge: Some(badge),
            selected: tree.selected.as_ref() == Some(&key),
        },
    );
    handle_branch(tree, &key, &response, chevron);
    let response = response.on_hover_text(format!("{} {}@{}:{}", conn.kind.label(), conn.user, conn.host, conn.port));
    response.context_menu(|ui| {
        if ui.button("新しいクエリ").clicked() {
            let database = Some(conn.database.clone()).filter(|d| !d.is_empty());
            actions.push(Action::OpenQuery { project, connection, database });
            ui.close();
        }
        if ui.button("再読み込み").clicked() {
            actions.push(Action::Refresh { project, connection });
            ui.close();
        }
        ui.separator();
        if ui.button("編集…").clicked() {
            actions.push(Action::EditConnection { project, connection });
            ui.close();
        }
        if ui.button("削除…").clicked() {
            actions.push(Action::ConfirmDeleteConnection { project, connection });
            ui.close();
        }
    });
    if !tree.is_expanded(&key) {
        return;
    }

    let mut nodes = match tree.databases.entry(connection).or_default() {
        Loadable::Idle => {
            actions.push(Action::LoadDatabases { project, connection });
            status_line(ui, 1, "", false);
            return;
        }
        Loadable::Loading => {
            status_line(ui, 1, "", false);
            return;
        }
        Loadable::Failed(e) => {
            let e = e.clone();
            status_line(ui, 1, &e, true);
            if ui.button("再試行").clicked() {
                actions.push(Action::LoadDatabases { project, connection });
            }
            return;
        }
        // Taken out so the loop below can borrow `tree` for expansion state.
        Loadable::Ready(nodes) => std::mem::take(nodes),
    };
    for node in nodes.iter_mut() {
        database_node(ui, project, connection, node, tree, filter, actions);
    }
    if let Some(Loadable::Ready(slot)) = tree.databases.get_mut(&connection) {
        *slot = nodes;
    }
}

fn database_node(
    ui: &mut egui::Ui,
    project: Uuid,
    connection: Uuid,
    node: &mut DbNode,
    tree: &mut TreeState,
    filter: &str,
    actions: &mut Vec<Action>,
) {
    let database = node.name.clone();
    let key = NodeKey::Database(connection, database.clone());
    let pal = palette(ui);
    let (response, chevron) = row(
        ui,
        &key,
        Row {
            depth: 1,
            expandable: true,
            expanded: tree.is_expanded(&key),
            icon: Icon::Database,
            icon_color: pal.icon_db,
            label: &database,
            badge: None,
            selected: tree.selected.as_ref() == Some(&key),
        },
    );
    handle_branch(tree, &key, &response, chevron);
    let mut reload = false;
    response.context_menu(|ui| {
        if ui.button("新しいクエリ").clicked() {
            actions.push(Action::OpenQuery { project, connection, database: Some(database.clone()) });
            ui.close();
        }
        if ui.button("再読み込み").clicked() {
            reload = true;
            ui.close();
        }
        if ui.button("新しいテーブル…").clicked() {
            actions.push(Action::OpenDesign { project, connection, database: database.clone(), table: None });
            ui.close();
        }
        ui.separator();
        if ui.button("ダンプを出力…").clicked() {
            actions.push(Action::OpenDump { project, connection, database: database.clone() });
            ui.close();
        }
    });
    if reload {
        node.tables = Loadable::Idle;
    }
    if tree.is_expanded(&key) {
        tables_folder(ui, project, connection, node, tree, filter, actions);
    }
}

fn tables_folder(
    ui: &mut egui::Ui,
    project: Uuid,
    connection: Uuid,
    node: &DbNode,
    tree: &mut TreeState,
    filter: &str,
    actions: &mut Vec<Action>,
) {
    let database = node.name.clone();
    let tables = match &node.tables {
        Loadable::Idle => {
            actions.push(Action::LoadTables { project, connection, database });
            status_line(ui, 2, "", false);
            return;
        }
        Loadable::Loading => {
            status_line(ui, 2, "", false);
            return;
        }
        Loadable::Failed(e) => {
            status_line(ui, 2, e, true);
            return;
        }
        Loadable::Ready(tables) => tables,
    };
    let key = NodeKey::Tables(connection, database.clone());
    // The folder starts open, so for this node the set records a *collapsed* folder.
    let expanded = tree.force_open || !filter.is_empty() || !tree.expanded.contains(&key);
    let pal = palette(ui);
    let (response, chevron) = row(
        ui,
        &key,
        Row {
            depth: 2,
            expandable: true,
            expanded,
            icon: Icon::Folder,
            icon_color: pal.icon_folder,
            label: "テーブル",
            badge: Some(tables.len().to_string()),
            selected: tree.selected.as_ref() == Some(&key),
        },
    );
    handle_branch(tree, &key, &response, chevron);
    response.context_menu(|ui| {
        if ui.button("新しいテーブル…").clicked() {
            actions.push(Action::OpenDesign { project, connection, database: database.clone(), table: None });
            ui.close();
        }
    });
    if !expanded {
        return;
    }
    for table in tables {
        // MySQL tables carry their database as schema; don't repeat it.
        let label = if table.schema.as_deref() == Some(database.as_str()) { table.name.clone() } else { table.label() };
        if !filter.is_empty() && !label.to_lowercase().contains(filter) {
            continue;
        }
        let key = NodeKey::Table(connection, database.clone(), table.clone());
        let (response, _) = row(
            ui,
            &key,
            Row {
                depth: 3,
                expandable: false,
                expanded: false,
                icon: Icon::Table,
                icon_color: pal.icon_table,
                label: &label,
                badge: None,
                selected: tree.selected.as_ref() == Some(&key),
            },
        );
        let open = Action::OpenTable { project, connection, database: database.clone(), table: table.clone() };
        if response.clicked() {
            tree.selected = Some(key.clone());
        }
        if response.double_clicked() {
            actions.push(open.clone());
        }
        response.on_hover_text("ダブルクリックで開く").context_menu(|ui| {
            if ui.button("テーブルを開く").clicked() {
                actions.push(open.clone());
                ui.close();
            }
            if ui.button("新しいクエリ").clicked() {
                actions.push(Action::OpenQuery { project, connection, database: Some(database.clone()) });
                ui.close();
            }
            ui.separator();
            if ui.button("構造を変更…").clicked() {
                actions.push(Action::OpenDesign { project, connection, database: database.clone(), table: Some(table.clone()) });
                ui.close();
            }
            if ui.button("テーブルを削除…").clicked() {
                actions.push(Action::ConfirmDropTable { project, connection, database: database.clone(), table: table.clone() });
                ui.close();
            }
        });
    }
}
