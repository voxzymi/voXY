//! The eframe application: menus, shortcuts, docking and dialogs.

use std::path::PathBuf;

use egui::{RichText, Ui};
use egui_dock::{DockArea, DockState};
use voxy_core::WorkingSpace;
use voxy_core::command::SetWorkingSpace;

use crate::actions::Action;
use crate::menu::{action_item, action_item_labelled};
use crate::panels::{Panels, Tab, default_layout, working_space_label};
use crate::state::{AppRequest, EditorState};
use crate::viewport::ViewportRenderer;

/// Product name, exactly as it must appear to users.
pub const PRODUCT_NAME: &str = "voXY";

/// The dock state for the active workspace, falling back to the default
/// arrangement when the active one is missing or its saved layout is unsound.
fn restore_workspace(prefs: &crate::prefs::Preferences) -> DockState<Tab> {
    let layout = prefs
        .workspaces
        .list
        .iter()
        .find(|w| w.name == prefs.workspaces.active)
        .map(|w| w.layout.as_str());
    crate::layout::restore(layout)
}

/// Actions that discard the current document and therefore ask first if it
/// has unsaved changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Discarding {
    New,
    Open,
    Quit,
}

pub struct VoxyApp {
    state: EditorState,
    dock: DockState<Tab>,
    /// The layout text last written to the preferences.
    saved_layout: Option<String>,
    /// The layout was changed by code (Reset Layout), not by a drag.
    layout_dirty: bool,
    viewport: Option<ViewportRenderer>,
    pending: Option<Discarding>,
    allow_close: bool,
    show_about: bool,
    /// An open Save / Rename Workspace name prompt.
    workspace_prompt: Option<WorkspacePrompt>,
}

/// Which name-prompt the Window menu opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WorkspaceAction {
    SaveNew,
    Rename,
}

/// The Save / Rename Workspace dialog's state.
#[derive(Debug, Clone)]
struct WorkspacePrompt {
    action: WorkspaceAction,
    name: String,
}

impl std::fmt::Debug for VoxyApp {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VoxyApp")
            .field("state", &self.state)
            .finish_non_exhaustive()
    }
}

impl VoxyApp {
    pub fn new(cc: &eframe::CreationContext<'_>, open: Option<PathBuf>) -> Self {
        crate::theme::apply(
            &cc.egui_ctx,
            crate::prefs::Theme::default(),
            crate::theme::ACCENT,
        );
        let viewport = cc
            .wgpu_render_state
            .clone()
            .map(|rs| ViewportRenderer::new(rs, cc.egui_ctx.clone()));
        if viewport.is_none() {
            tracing::error!("eframe did not provide a wgpu render state; the viewport is disabled");
        }
        let mut state = EditorState::new(EditorState::untitled());
        state.effect_presets_path = crate::effect_presets::default_path();
        if let Some(path) = &state.effect_presets_path {
            state.effect_presets = crate::effect_presets::load_from(path);
        }
        state.prefs_path = crate::prefs::default_path();
        if let Some(path) = &state.prefs_path {
            state.prefs = crate::prefs::Preferences::load_from(path);
        }
        state.install_ofx(crate::ofx::start(
            &state.prefs.ofx_plugin_paths,
            state.prefs.ofx_blocked.clone(),
        ));
        let mut viewport = viewport;
        if let (Some(v), Some(rt)) = (viewport.as_mut(), &state.ofx) {
            v.set_external(rt.clone());
        }
        state.keymap.load_saved(&state.prefs.shortcuts);
        state.choose_startup_tip(clock_seed());
        state.gpu_max_texture = viewport
            .as_ref()
            .map(ViewportRenderer::max_texture_dimension);
        if let Some(dir) = crate::prefs::recovery_dir() {
            state.enable_recovery(dir);
        }
        for c in state.keymap.conflicts() {
            tracing::warn!(
                "shortcut {:?} is bound to more than one action: {:?}",
                c.shortcut,
                c.actions
            );
        }
        if let Some(path) = open {
            state.open_path(&path);
        } else {
            state.offer_orphaned_recovery();
        }
        let dock = restore_workspace(&state.prefs);
        // A project opened at startup may carry its own layout; otherwise the
        // active workspace's layout is the live one.
        if state.pending_layout.is_none() {
            state.current_layout = crate::layout::to_text(&dock);
        }
        VoxyApp {
            saved_layout: crate::layout::to_text(&dock),
            layout_dirty: false,
            state,
            dock,
            viewport,
            pending: None,
            allow_close: false,
            show_about: false,
            workspace_prompt: None,
        }
    }

    fn request(&mut self, action: Discarding) {
        if self.state.history.is_dirty() {
            self.pending = Some(action);
        } else {
            self.perform(action, None);
        }
    }

    fn perform(&mut self, action: Discarding, ctx: Option<&egui::Context>) {
        match action {
            Discarding::New => self.state.new_document(),
            Discarding::Open => self.state.open_dialog(),
            Discarding::Quit => {
                self.allow_close = true;
                if let Some(ctx) = ctx {
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    /// Writes the dock layout to the preferences when the arrangement
    /// changed. The layout only changes when a drag or click ends (the button
    /// is released) or when it is reset, so nothing is serialised on the
    /// frames in between (including every playback frame).
    fn save_layout(&mut self, ctx: &egui::Context) {
        let released = ctx.input(|i| i.pointer.any_released());
        if !released && !std::mem::take(&mut self.layout_dirty) {
            return;
        }
        let Some(text) = crate::layout::to_text(&self.dock) else {
            return;
        };
        if self.saved_layout.as_deref() != Some(text.as_str()) {
            // The live arrangement belongs to the active workspace.
            let active = self.state.prefs.workspaces.active.clone();
            if let Some(ws) = self
                .state
                .prefs
                .workspaces
                .list
                .iter_mut()
                .find(|w| w.name == active)
            {
                ws.layout.clone_from(&text);
                self.state.save_prefs();
            }
            self.state.current_layout = Some(text.clone());
            self.saved_layout = Some(text);
        }
    }

    /// Records `self.dock`'s text as both the last-saved layout and the live
    /// per-project layout (saved into the project's `ui_state`).
    fn remember_layout(&mut self) {
        let text = crate::layout::to_text(&self.dock);
        self.saved_layout.clone_from(&text);
        self.state.current_layout = text;
    }

    /// Switches to the workspace `name`: applies its layout and makes it
    /// active.
    fn apply_workspace(&mut self, name: &str) {
        let Some(layout) = self
            .state
            .prefs
            .workspaces
            .list
            .iter()
            .find(|w| w.name == name)
            .map(|w| w.layout.clone())
        else {
            return;
        };
        self.dock = crate::layout::restore(Some(&layout));
        name.clone_into(&mut self.state.prefs.workspaces.active);
        self.remember_layout();
        self.state.save_prefs();
    }

    /// Saves the current arrangement as a new workspace named `name` and makes
    /// it active. The caller ensures `name` is free.
    fn save_workspace_as(&mut self, name: &str) {
        let Some(layout) = crate::layout::to_text(&self.dock) else {
            return;
        };
        self.state.prefs.workspaces.add(name.to_owned(), layout);
        self.remember_layout();
        self.state.save_prefs();
    }

    /// Renames the active workspace.
    fn rename_active_workspace(&mut self, name: &str) {
        self.state.prefs.workspaces.rename_active(name.to_owned());
        self.state.save_prefs();
    }

    /// Deletes the active workspace and switches to the first remaining one.
    fn delete_active_workspace(&mut self) {
        if let Some(layout) = self.state.prefs.workspaces.delete_active() {
            self.dock = crate::layout::restore(Some(&layout));
            self.remember_layout();
        }
        self.state.save_prefs();
    }

    /// Draws the Save / Rename Workspace name prompt if it is open.
    fn workspace_prompt(&mut self, ctx: &egui::Context) {
        let Some(mut prompt) = self.workspace_prompt.take() else {
            return;
        };
        let mut outcome: Option<bool> = None;
        let title = match prompt.action {
            WorkspaceAction::SaveNew => "Save Workspace",
            WorkspaceAction::Rename => "Rename Workspace",
        };
        egui::Modal::new(egui::Id::new("voxy-workspace-prompt")).show(ctx, |ui| {
            ui.set_width(320.0);
            ui.heading(title);
            ui.horizontal(|ui| {
                ui.label("Name:");
                let edit = ui.text_edit_singleline(&mut prompt.name);
                edit.request_focus();
            });
            let trimmed = prompt.name.trim();
            // A name is valid when non-empty and free — except that Rename may
            // keep the active workspace's own name.
            let active = &self.state.prefs.workspaces.active;
            let clashes = self.state.prefs.workspaces.contains(trimmed)
                && !(prompt.action == WorkspaceAction::Rename && trimmed == active);
            let valid = !trimmed.is_empty() && !clashes;
            if clashes {
                ui.colored_label(
                    egui::Color32::from_rgb(230, 70, 70),
                    "A workspace already uses that name.",
                );
            }
            ui.add_space(4.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.add_enabled(valid, egui::Button::new("OK")).clicked() {
                    outcome = Some(true);
                }
                if ui.button("Cancel").clicked() {
                    outcome = Some(false);
                }
            });
        });
        match outcome {
            Some(true) => {
                let name = prompt.name.trim().to_owned();
                match prompt.action {
                    WorkspaceAction::SaveNew => self.save_workspace_as(&name),
                    WorkspaceAction::Rename => self.rename_active_workspace(&name),
                }
            }
            Some(false) => {}
            None => self.workspace_prompt = Some(prompt),
        }
    }

    /// Applies the live appearance preferences to the egui context each frame,
    /// so a change in Settings takes effect without a restart. Theme sets the
    /// visuals; interface scale sets the zoom. Timeline density is read where
    /// the timeline draws its rows.
    fn apply_appearance(&self, ctx: &egui::Context) {
        let appearance = &self.state.prefs.appearance;
        crate::theme::apply(
            ctx,
            appearance.theme,
            crate::theme::accent_color(&appearance.accent),
        );
        let zoom = appearance.ui_scale.factor().unwrap_or(1.0);
        if (ctx.zoom_factor() - zoom).abs() > f32::EPSILON {
            ctx.set_zoom_factor(zoom);
        }
    }

    /// Runs the actions whose shortcuts were pressed this frame. An action
    /// that cannot run says why in the status bar and does nothing.
    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Text fields keep their own editing shortcuts.
        // The shortcut editor reads keys itself while it is open, and the
        // Settings dialog is modal, so shortcuts behind it do not fire.
        if self.state.shortcut_editor.is_some()
            || self.state.settings.is_some()
            || self.workspace_prompt.is_some()
        {
            return;
        }
        // Space over the viewport is play/pause *or* the start of a pan: the
        // press is held back and decided when Space comes up (design-ux 8.4).
        use crate::viewport_nav::{Gate, space_gate};
        let space_down = ctx.input(|i| i.key_down(egui::Key::Space));
        let gate = space_gate(
            self.state.view.space_held,
            space_down,
            self.state.view.panned,
        );
        if gate != Gate::Wait {
            self.state.view.space_held = false;
            if gate == Gate::Fire {
                self.run(Action::TransportPlayPause);
            }
        }
        let typing = ctx.egui_wants_keyboard_input();
        let project_focused = self.state.project.focused;
        let space_pressed = ctx.input(|i| i.key_pressed(egui::Key::Space) && i.modifiers.is_none());
        let fired = ctx.input_mut(|i| self.state.keymap.dispatch(i, project_focused, typing));
        for action in fired {
            if action == Action::TransportPlayPause && space_pressed && self.state.view.hovered {
                self.state.view.space_held = true;
                self.state.view.panned = false;
                continue;
            }
            if let Err(why) = self.state.availability(action) {
                self.state.info(why);
            } else {
                self.run(action);
            }
        }
    }

    /// Runs `action`, passing the requests that need confirmation to the
    /// unsaved-changes flow.
    fn run(&mut self, action: Action) {
        if let Some(request) = self.state.perform(action) {
            self.handle(request);
        }
    }

    fn handle(&mut self, request: AppRequest) {
        self.request(match request {
            AppRequest::NewProject => Discarding::New,
            AppRequest::Open => Discarding::Open,
            AppRequest::Quit => Discarding::Quit,
        });
    }

    fn item(&mut self, ui: &mut Ui, action: Action) {
        if let Some(request) = action_item(ui, &mut self.state, action) {
            self.handle(request);
        }
    }

    fn item_labelled(&mut self, ui: &mut Ui, action: Action, label: &str) {
        if let Some(request) = action_item_labelled(ui, &mut self.state, action, label) {
            self.handle(request);
        }
    }

    fn menu_bar(&mut self, ui: &mut Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.menu_button("File", |ui| {
                ui.menu_button("New", |ui| {
                    self.item_labelled(ui, Action::FileNewProject, "Project");
                    self.item(ui, Action::FileNewComposition);
                    self.item(ui, Action::FileNewCompositionFromFootage);
                    self.item(ui, Action::ProjectNewFolder);
                });
                self.item(ui, Action::FileOpen);
                self.item(ui, Action::FileImport);
                self.item(ui, Action::FilePaste);
                ui.separator();
                self.item(ui, Action::FileSave);
                self.item(ui, Action::FileSaveAs);
                ui.separator();
                self.item(ui, Action::FileQuit);
            });
            ui.menu_button("Edit", |ui| {
                let undo = self
                    .state
                    .history
                    .undo_label()
                    .map_or_else(|| "Undo".to_owned(), |l| format!("Undo {l}"));
                self.item_labelled(ui, Action::EditUndo, &undo);
                let redo = self
                    .state
                    .history
                    .redo_label()
                    .map_or_else(|| "Redo".to_owned(), |l| format!("Redo {l}"));
                self.item_labelled(ui, Action::EditRedo, &redo);
                ui.separator();
                self.item(ui, Action::EditKeyboardShortcuts);
                self.item(ui, Action::EditPreferences);
            });
            ui.menu_button("Layer", |ui| {
                self.item(ui, Action::LayerNewSolid);
                self.item(ui, Action::LayerNewAdjustment);
                ui.separator();
                self.item(ui, Action::FileImport);
                ui.separator();
                self.item(ui, Action::LayerDelete);
                ui.separator();
                self.item(ui, Action::RevealSourceInProject);
                self.item(ui, Action::RevealInFileManager);
            });
            ui.menu_button("Effect", |ui| {
                self.item(ui, Action::EffectApplyLast);
                ui.separator();
                self.item(ui, Action::EffectCopy);
                self.item(ui, Action::EffectPaste);
                self.item(ui, Action::EffectDuplicate);
                ui.separator();
                self.item(ui, Action::EffectToggle);
                self.item(ui, Action::EffectMoveUp);
                self.item(ui, Action::EffectMoveDown);
                self.item(ui, Action::EffectReset);
                ui.separator();
                self.item(ui, Action::EffectSolo);
                self.item(ui, Action::EffectSplit);
                ui.separator();
                self.item(ui, Action::EffectRemove);
                self.item(ui, Action::EffectRemoveAll);
            });
            ui.menu_button("Keyframe", |ui| {
                self.item(ui, Action::EaseCopy);
                self.item(ui, Action::EasePaste);
                ui.separator();
                ui.label(RichText::new("Apply to selected keyframes").weak());
                self.item(ui, Action::EaseApplySpring);
                self.item(ui, Action::EaseApplyBounce);
                self.item(ui, Action::EaseApplyOscillation);
                self.item(ui, Action::EaseApplySteps);
                self.item(ui, Action::EaseApplySteppedRamp);
            });
            ui.menu_button("Composition", |ui| {
                self.item(ui, Action::CompositionSettings);
                self.item(ui, Action::CompositionGoToParent);
                ui.menu_button("Viewport", |ui| {
                    for action in crate::viewport_nav::VIEW_MENU {
                        self.item(ui, action);
                    }
                });
                ui.separator();
                crate::project_panel::reveal_in_composition_menu(ui, &mut self.state);
                ui.separator();
                ui.label(RichText::new("Working color space").weak());
                let current = self.state.history.current().meta.working_space;
                for space in [WorkingSpace::Linear, WorkingSpace::SrgbCompat] {
                    if ui
                        .radio(current == space, working_space_label(space))
                        .clicked()
                        && current != space
                    {
                        self.state.execute(SetWorkingSpace(space));
                    }
                }
            });
            ui.menu_button("Window", |ui| {
                ui.label(RichText::new("Workspace").weak());
                let active = self.state.prefs.workspaces.active.clone();
                let names: Vec<String> = self
                    .state
                    .prefs
                    .workspaces
                    .list
                    .iter()
                    .map(|w| w.name.clone())
                    .collect();
                for name in names {
                    if ui.radio(active == name, &name).clicked() && active != name {
                        self.apply_workspace(&name);
                        ui.close();
                    }
                }
                if ui.button("Save Workspace…").clicked() {
                    self.workspace_prompt = Some(WorkspacePrompt {
                        action: WorkspaceAction::SaveNew,
                        name: String::new(),
                    });
                    ui.close();
                }
                if ui.button("Rename Workspace…").clicked() {
                    self.workspace_prompt = Some(WorkspacePrompt {
                        action: WorkspaceAction::Rename,
                        name: active.clone(),
                    });
                    ui.close();
                }
                let can_delete = self.state.prefs.workspaces.list.len() > 1;
                if ui
                    .add_enabled(can_delete, egui::Button::new("Delete Workspace"))
                    .on_disabled_hover_text("The last workspace cannot be deleted.")
                    .clicked()
                {
                    self.delete_active_workspace();
                    ui.close();
                }
                ui.separator();
                // A ticked panel is open: clicking focuses it. An unticked one
                // is closed: clicking reopens it.
                for tab in Tab::ALL {
                    let open = self.dock.find_tab(&tab).is_some();
                    if ui.selectable_label(open, tab.title()).clicked() {
                        if let Some(path) = self.dock.find_tab(&tab) {
                            let _ = self.dock.set_active_tab(path);
                        } else {
                            self.dock.push_to_first_leaf(tab);
                            self.layout_dirty = true;
                        }
                        ui.close();
                    }
                }
                ui.separator();
                ui.label(RichText::new("Double-click a precomp layer").weak());
                for (choice, label) in [
                    (
                        crate::prefs::PrecompOpen::CurrentTab,
                        "Navigate in this tab",
                    ),
                    (crate::prefs::PrecompOpen::OwnTab, "Open in its own tab"),
                ] {
                    let current = self.state.prefs.precomp_double_click;
                    if ui.radio(current == choice, label).clicked() && current != choice {
                        self.state.prefs.precomp_double_click = choice;
                        self.state.save_prefs();
                    }
                }
                ui.separator();
                let mut tips = self.state.prefs.show_tips;
                if ui.checkbox(&mut tips, "Show Tips").changed() {
                    self.state.prefs.show_tips = tips;
                    self.state.save_prefs();
                }
                if ui.button("Reset Layout").clicked() {
                    // Reset the active workspace to its built-in arrangement.
                    let active = self.state.prefs.workspaces.active.clone();
                    self.dock = crate::panels::builtin_workspaces()
                        .into_iter()
                        .find(|(name, _)| *name == active)
                        .map_or_else(default_layout, |(_, dock)| dock);
                    self.layout_dirty = true;
                    ui.close();
                }
            });
            ui.menu_button("Help", |ui| {
                if ui.button(format!("About {PRODUCT_NAME}")).clicked() {
                    self.show_about = true;
                }
            });
        });
    }

    fn status_bar(&mut self, ui: &mut Ui) {
        // A running background import shows its progress and a Cancel button,
        // ahead of everything else.
        if let Some((done, total)) = self
            .state
            .import_job
            .as_ref()
            .map(crate::import::ImportJob::progress)
        {
            ui.horizontal(|ui| {
                if ui.button("Cancel").clicked() {
                    self.state.cancel_import();
                }
                ui.label(format!("Importing {done} of {total}…"));
                if total > 0 {
                    ui.add(egui::ProgressBar::new(done as f32 / total as f32).desired_width(120.0));
                }
            });
            return;
        }
        ui.horizontal(|ui| {
            let dirty = if self.state.history.is_dirty() {
                " •"
            } else {
                ""
            };
            ui.label(RichText::new(format!("{}{dirty}", self.state.display_name())).strong());
            let doc = self.state.history.current().clone();
            ui.separator();
            if let Some(comp) = self.state.comp() {
                ui.label(format!(
                    "{}×{} · {}",
                    comp.width, comp.height, comp.frame_rate
                ));
            } else {
                ui.label("No composition");
            }
            ui.separator();
            ui.label(working_space_label(doc.meta.working_space));
            if let Some(v) = &self.viewport
                && !v.last_report.missing_assets.is_empty()
            {
                ui.separator();
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    format!(
                        "{} missing media file(s)",
                        v.last_report.missing_assets.len()
                    ),
                );
            }
            if let Some(v) = &self.viewport {
                let cache = v.media.cache_stats();
                if cache.frames > 0 {
                    ui.separator();
                    ui.weak(format!(
                        "Video cache: {} frames, {} of {} MB",
                        cache.frames,
                        cache.bytes >> 20,
                        cache.budget >> 20
                    ))
                    .on_hover_text(format!(
                        "Decoded video frames kept in memory.\n{} hits, {} misses, {} evicted",
                        cache.hits, cache.misses, cache.evictions
                    ));
                }
            }
            if let Some(label) = self.state.transport.output_label() {
                ui.separator();
                ui.weak(label);
            }
            if let Some(s) = &self.state.status {
                ui.separator();
                if s.is_error {
                    ui.colored_label(ui.visuals().error_fg_color, &s.text);
                } else {
                    ui.weak(&s.text);
                }
            }
        });
    }

    fn dialogs(&mut self, ctx: &egui::Context) {
        crate::comp_dialog::show(ctx, &mut self.state);
        crate::footage::show_prompt(ctx, &mut self.state);
        crate::shortcut_editor::show(ctx, &mut self.state);
        crate::settings::show(ctx, &mut self.state);
        self.workspace_prompt(ctx);
        if let Some(action) = self.pending {
            let name = self.state.display_name();
            let mut choice = None;
            egui::Modal::new(egui::Id::new("voxy-unsaved")).show(ctx, |ui| {
                ui.heading("Unsaved changes");
                ui.label(format!("Save changes to “{name}” before continuing?"));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Save").clicked() {
                        choice = Some(1);
                    }
                    if ui.button("Don’t Save").clicked() {
                        choice = Some(2);
                    }
                    if ui.button("Cancel").clicked() {
                        choice = Some(0);
                    }
                });
            });
            match choice {
                Some(1) => {
                    self.pending = None;
                    if self.state.save() {
                        self.perform(action, Some(ctx));
                    }
                }
                Some(2) => {
                    self.pending = None;
                    self.perform(action, Some(ctx));
                }
                Some(_) => self.pending = None,
                None => {}
            }
        }
        if let Some(offer) = self.state.pending_recovery.clone() {
            let what = offer.project.as_ref().map_or_else(
                || "an untitled project".to_owned(),
                |p| {
                    format!(
                        "“{}”",
                        p.file_stem()
                            .map_or_else(|| p.to_string_lossy(), |s| s.to_string_lossy())
                    )
                },
            );
            let when = crate::recovery::describe_age(std::time::SystemTime::now(), offer.modified);
            let mut choice = None;
            egui::Modal::new(egui::Id::new("voxy-recovery")).show(ctx, |ui| {
                ui.heading("Recover unsaved changes?");
                ui.label(format!(
                    "voXY did not shut down cleanly last time. It kept a copy of {what} saved {when}."
                ));
                if offer.project.is_some() {
                    ui.label("It is newer than the project file, which is untouched until you save.");
                }
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Recover").clicked() {
                        choice = Some(true);
                    }
                    if ui
                        .button("Discard")
                        .on_hover_text("Delete the autosaved copy. This cannot be undone.")
                        .clicked()
                    {
                        choice = Some(false);
                    }
                });
            });
            match choice {
                Some(true) => self.state.recover(),
                Some(false) => self.state.discard_recovery(),
                None => {}
            }
        }
        if self.show_about {
            egui::Modal::new(egui::Id::new("voxy-about")).show(ctx, |ui| {
                ui.heading(PRODUCT_NAME);
                ui.label(format!("Version {}", env!("CARGO_PKG_VERSION")));
                ui.label("A desktop motion-graphics and video editor.");
                ui.add_space(8.0);
                if ui.button("Close").clicked() {
                    self.show_about = false;
                }
            });
        }
    }
}

impl eframe::App for VoxyApp {
    /// A clean exit removes the autosave. A close the user did not confirm
    /// while there were unsaved changes (the system ending the session, say)
    /// keeps it, like a crash.
    fn on_exit(&mut self) {
        self.state.finish_session(self.allow_close);
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.apply_appearance(&ctx);

        // A project just opened may carry its own layout; it wins over the
        // active workspace (design §6). Applied once, the frame after the open.
        if let Some(layout) = self.state.pending_layout.take() {
            self.dock = crate::layout::restore(Some(&layout));
            self.remember_layout();
        }

        if ctx.input(|i| i.viewport().close_requested())
            && !self.allow_close
            && self.state.history.is_dirty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            self.pending = Some(Discarding::Quit);
        }

        if self.pending.is_none()
            && !self.show_about
            && self.state.comp_dialog.is_none()
            && self.state.pending_recovery.is_none()
        {
            self.shortcuts(&ctx);
        }

        // Autosave: not mid-drag, while typing, or behind a dialog; and wake
        // up now and then while there are unsaved changes, since egui only
        // draws frames on input.
        let busy = ctx.input(|i| i.pointer.any_down())
            || ctx.egui_wants_keyboard_input()
            || self.pending.is_some()
            || self.state.comp_dialog.is_some();
        self.state.autosave_tick(std::time::Instant::now(), busy);
        if self.state.history.is_dirty() {
            ctx.request_repaint_after(std::time::Duration::from_secs(5));
        }

        // Playback: the master clock moves the playhead.
        if let Some(comp) = self.state.comp()
            && let Some(t) =
                self.state
                    .transport
                    .tick(self.state.time, comp.duration, comp.frame_rate)
        {
            self.state.time = t;
        }
        if self.state.transport.is_playing() {
            ctx.request_repaint();
        }
        self.state.sync_ofx_sequence();

        // Drive any background import: drains probe results, applies the
        // import when every file is in, and repaints while it runs.
        self.state.poll_import(&ctx);

        if let Some(text) = self.state.outgoing_clipboard.take() {
            ctx.copy_text(text);
        }

        egui::Panel::top("voxy-menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("voxy-status").show(ui, |ui| self.status_bar(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            let mut panels = Panels {
                state: &mut self.state,
                viewport: self.viewport.as_mut(),
                // The last panel cannot be closed, so the dock is never empty.
                closeable: self.dock.iter_all_tabs().count() > 1,
            };
            DockArea::new(&mut self.dock)
                .style(egui_dock::Style::from_egui(ui.style().as_ref()))
                .show_leaf_close_all_buttons(false)
                .show_close_buttons(true)
                .show_inside(ui, &mut panels);
        });

        self.dialogs(&ctx);
        self.state.fix_selection();
        self.save_layout(&ctx);

        // A drag or text edit has ended: the next edit starts a new undo step.
        if !ctx.input(|i| i.pointer.any_down()) && !ctx.egui_wants_keyboard_input() {
            self.state.history.end_interaction();
        }
    }
}

/// A seed from the clock, for picking the Tip of the Day (and nothing else).
fn clock_seed() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prefs::Preferences;

    #[test]
    fn restore_uses_the_active_workspace_and_falls_back_when_missing() {
        let mut prefs = Preferences::default();
        // The default active workspace is Edit (the default arrangement).
        let edit = restore_workspace(&prefs);
        assert!(crate::layout::sound(&edit));
        assert_eq!(
            crate::layout::to_text(&edit).unwrap(),
            crate::layout::to_text(&default_layout()).unwrap(),
        );
        // Switching the active workspace restores its arrangement.
        prefs.workspaces.active = "Minimal".to_owned();
        assert_eq!(
            crate::layout::to_text(&restore_workspace(&prefs)).unwrap(),
            crate::layout::to_text(&crate::panels::minimal_layout()).unwrap(),
        );
        // An unknown active workspace falls back to a sound default.
        prefs.workspaces.active = "Nope".to_owned();
        assert!(crate::layout::sound(&restore_workspace(&prefs)));
    }
}
