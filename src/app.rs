use eframe::egui::{self, Color32};
use std::error::Error;
use tokio::runtime::{Builder, Runtime};

use crate::serial::{SerialController, SerialSnapshot};

type AppResult<T> = Result<T, Box<dyn Error + Send + Sync>>;
const DEVICE_BAUD_RATE: u32 = 115_200;
const FIRMWARE_OCXO_HZ_MIN: u32 = 1_000_000;
const FIRMWARE_OCXO_HZ_MAX: u32 = 200_000_000;
const FIRMWARE_VCO_HZ_MIN: u64 = 2_500_000_000;
const FIRMWARE_VCO_HZ_MAX: u64 = 3_000_000_000;
const EEPROM_PROFILE_BLOCK_START: u8 = 7;
const EEPROM_PROFILE_BLOCK_SIZE: u8 = 47;
const EEPROM_MULTIPLIER_OFFSET: u8 = 0;
const STARTUP_WINDOW_CONTENT_BUFFER: f32 = 20.0;
const STARTUP_WINDOW_RESIZE_EPSILON: f32 = 4.0;
const STARTUP_WINDOW_MIN_WIDTH: f32 = 360.0;
const STARTUP_WINDOW_MIN_HEIGHT: f32 = 560.0;

struct ProfileEditor {
    profile_number: u8,
    output_hz: [String; 3],
    multiplier: String,
}

impl ProfileEditor {
    fn new(profile_number: u8) -> Self {
        Self {
            profile_number,
            output_hz: [
                "40000000".to_owned(),
                "25000000".to_owned(),
                "24000000".to_owned(),
            ],
            multiplier: "270".to_owned(),
        }
    }

    fn title(&self) -> String {
        format!("Profile {}", self.profile_number)
    }
}

pub struct TokioEguiApp {
    _runtime: Runtime,
    controller: SerialController,
    snapshot: SerialSnapshot,
    selected_port: String,
    ocxo_hz: String,
    profiles: [ProfileEditor; 2],
    profile_to_load: u8,
    advanced_settings_enabled: bool,
    show_factory_reset_confirm: bool,
    startup_auto_connect_attempted: bool,
    startup_window_fit_complete: bool,
    last_port_scan_generation: u64,
    last_readback_generation: u64,
}

impl TokioEguiApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> AppResult<Self> {
        configure_theme(&cc.egui_ctx);

        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("ocxo-tokio")
            .enable_io()
            .enable_time()
            .build()?;

        let controller = SerialController::spawn(&runtime, cc.egui_ctx.clone());
        let snapshot = controller.snapshot();

        Ok(Self {
            _runtime: runtime,
            controller,
            snapshot,
            selected_port: String::new(),
            ocxo_hz: "10000000".to_owned(),
            profiles: [ProfileEditor::new(1), ProfileEditor::new(2)],
            profile_to_load: 1,
            advanced_settings_enabled: false,
            show_factory_reset_confirm: false,
            startup_auto_connect_attempted: false,
            startup_window_fit_complete: false,
            last_port_scan_generation: 0,
            last_readback_generation: 0,
        })
    }

    fn sync_snapshot(&mut self) {
        let previous_connected_port = self.snapshot.connected_port.clone();

        if let Some(snapshot) = self.controller.try_snapshot() {
            self.snapshot = snapshot;
        }

        if self.snapshot.port_scan_generation != self.last_port_scan_generation {
            self.last_port_scan_generation = self.snapshot.port_scan_generation;
            self.apply_default_port_selection();

            if !self.startup_auto_connect_attempted {
                self.startup_auto_connect_attempted = true;
                self.auto_connect_default_device_on_startup();
            }
        }

        if self.snapshot.readback_generation != self.last_readback_generation {
            self.last_readback_generation = self.snapshot.readback_generation;
            self.apply_device_readback();
        }

        if previous_connected_port != self.snapshot.connected_port
            && self.snapshot.connected_port.is_some()
        {
            self.read_device_profiles();
        }
    }

    fn apply_default_port_selection(&mut self) {
        if let Some(port) = self
            .snapshot
            .ports
            .iter()
            .find(|port| port.is_default_device)
        {
            self.selected_port = port.port_name.clone();
            return;
        }

        let selection_still_exists = self
            .snapshot
            .ports
            .iter()
            .any(|port| port.port_name == self.selected_port);

        if selection_still_exists {
            return;
        }

        if let Some(port) = self.snapshot.ports.first() {
            self.selected_port = port.port_name.clone();
        } else {
            self.selected_port.clear();
        }
    }

    fn connect(&mut self) {
        if self.selected_port.trim().is_empty() {
            self.snapshot.last_error = Some("select a serial port first".to_owned());
            return;
        }

        self.controller
            .connect(self.selected_port.trim().to_owned(), DEVICE_BAUD_RATE);
    }

    fn auto_connect_default_device_on_startup(&mut self) {
        let has_default_device = self
            .snapshot
            .ports
            .iter()
            .any(|port| port.is_default_device);

        if has_default_device && self.snapshot.connected_port.is_none() {
            self.connect();
        }
    }

    fn send_command(&self, command: impl Into<String>) {
        let command = command.into();
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return;
        }

        self.controller.send_line(trimmed.to_owned());
    }

    fn apply_device_readback(&mut self) {
        let Some(readback_output_hz) = self.snapshot.readback_output_hz else {
            return;
        };

        if let Some(ocxo_hz) = self.snapshot.readback_ocxo_hz {
            self.ocxo_hz = ocxo_hz.to_string();
        }

        for (profile_index, profile_outputs) in readback_output_hz.iter().enumerate() {
            for (output_index, frequency_hz) in profile_outputs.iter().enumerate() {
                self.profiles[profile_index].output_hz[output_index] = frequency_hz.to_string();
            }
        }

        if let Some(multiplier) = self.snapshot.readback_multiplier {
            for (profile_index, value) in multiplier.iter().enumerate() {
                self.profiles[profile_index].multiplier = value.to_string();
            }
        }

        if let Some(active_profile) = self.snapshot.readback_active_profile {
            if (1..=2).contains(&active_profile) {
                self.profile_to_load = active_profile;
            }
        }
    }

    fn read_device_profiles(&mut self) {
        if self.snapshot.connected_port.is_none() {
            self.snapshot.last_error =
                Some("connect to the virtual serial port before reading".to_owned());
            return;
        }

        self.snapshot.last_error = None;
        self.send_command("dump");
    }

    fn write_device_profiles(&mut self) {
        if self.snapshot.connected_port.is_none() {
            self.snapshot.last_error =
                Some("connect to the virtual serial port before writing".to_owned());
            return;
        }

        let ocxo_hz = match self.ocxo_hz.trim().parse::<u32>() {
            Ok(value) if (FIRMWARE_OCXO_HZ_MIN..=FIRMWARE_OCXO_HZ_MAX).contains(&value) => value,
            Ok(_) => {
                self.snapshot.last_error = Some(format!(
                    "OCXO frequency must be between {FIRMWARE_OCXO_HZ_MIN} and {FIRMWARE_OCXO_HZ_MAX} Hz"
                ));
                return;
            }
            Err(_) => {
                self.snapshot.last_error = Some("OCXO frequency is not a valid integer".to_owned());
                return;
            }
        };

        let mut commands = Vec::new();
        let mut multiplier_by_profile = [0_u16; 2];
        let mut output_hz_by_profile = [[0_u32; 3]; 2];

        for (profile_index, profile) in self.profiles.iter().enumerate() {
            let multiplier = match profile.multiplier.trim().parse::<u16>() {
                Ok(value) if (1..=0x0FFF).contains(&value) => value,
                Ok(_) => {
                    self.snapshot.last_error = Some(format!(
                        "profile {} multiplier must be between 1 and 4095",
                        profile.profile_number
                    ));
                    return;
                }
                Err(_) => {
                    self.snapshot.last_error = Some(format!(
                        "profile {} multiplier is not a valid integer",
                        profile.profile_number
                    ));
                    return;
                }
            };

            let vco_hz = ocxo_hz as u64 * multiplier as u64;
            if !(FIRMWARE_VCO_HZ_MIN..=FIRMWARE_VCO_HZ_MAX).contains(&vco_hz) {
                self.snapshot.last_error = Some(format!(
                    "profile {} multiplier produces a VCO frequency outside {}..={} Hz",
                    profile.profile_number, FIRMWARE_VCO_HZ_MIN, FIRMWARE_VCO_HZ_MAX
                ));
                return;
            }

            multiplier_by_profile[profile_index] = multiplier;

            for (index, frequency_input) in profile.output_hz.iter().enumerate() {
                let output_number = index + 1;
                let frequency_hz = match frequency_input.trim().parse::<u32>() {
                    Ok(value) if value > 0 => value,
                    Ok(_) => {
                        self.snapshot.last_error = Some(format!(
                            "profile {} output {} must be greater than zero",
                            profile.profile_number, output_number
                        ));
                        return;
                    }
                    Err(_) => {
                        self.snapshot.last_error = Some(format!(
                            "profile {} output {} is not a valid integer",
                            profile.profile_number, output_number
                        ));
                        return;
                    }
                };

                output_hz_by_profile[profile_index][index] = frequency_hz;
            }
        }

        commands.push("pro1".to_owned());
        append_multiplier_poke_commands(&mut commands, 1, multiplier_by_profile[0]);
        commands.push(format!("ocxo {ocxo_hz}"));
        append_multiplier_poke_commands(&mut commands, 2, multiplier_by_profile[1]);

        for (profile_index, profile) in self.profiles.iter().enumerate() {
            commands.push(format!("pro{}", profile.profile_number));

            for (index, frequency_hz) in output_hz_by_profile[profile_index].iter().enumerate() {
                let output_number = index + 1;
                commands.push(format!("fq{output_number} {frequency_hz}"));
            }
        }

        commands.push(format!("pro{}", self.profile_to_load));
        commands.push("load".to_owned());

        self.snapshot.last_error = None;
        for command in commands {
            self.send_command(command);
        }
    }

    fn reset_device_to_factory_defaults(&mut self) {
        if self.snapshot.connected_port.is_none() {
            self.snapshot.last_error = Some(
                "connect to the virtual serial port before resetting to factory defaults"
                    .to_owned(),
            );
            return;
        }

        self.snapshot.last_error = None;
        self.send_command("fact");
        self.send_command("load");
        self.send_command("dump");
    }

    fn fit_startup_window(
        &mut self,
        ctx: &egui::Context,
        panel_left: f32,
        panel_top: f32,
        panel_right: f32,
        panel_bottom: f32,
        content_left: f32,
        content_top: f32,
        content_right: f32,
        content_bottom: f32,
    ) {
        if self.startup_window_fit_complete
            || panel_right <= panel_left
            || panel_bottom <= panel_top
            || !content_left.is_finite()
            || !content_top.is_finite()
        {
            return;
        }

        let horizontal_gap = (content_left - panel_left).max(0.0);
        let vertical_gap = (content_top - panel_top).max(0.0);
        let desired_width =
            ((content_right - content_left) + horizontal_gap * 2.0 + STARTUP_WINDOW_CONTENT_BUFFER)
                .max(STARTUP_WINDOW_MIN_WIDTH)
                .round();
        let desired_height =
            ((content_bottom - content_top) + vertical_gap * 2.0 + STARTUP_WINDOW_CONTENT_BUFFER)
                .max(STARTUP_WINDOW_MIN_HEIGHT)
                .round();

        let current_size = ctx.content_rect().size();
        if (desired_width - current_size.x).abs() <= STARTUP_WINDOW_RESIZE_EPSILON
            && (desired_height - current_size.y).abs() <= STARTUP_WINDOW_RESIZE_EPSILON
        {
            self.startup_window_fit_complete = true;
            return;
        }

        ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
            desired_width,
            desired_height,
        )));
    }

    fn render_profile_editor(
        &mut self,
        ui: &mut egui::Ui,
        profile_index: usize,
        advanced_settings_enabled: bool,
        group_width: f32,
    ) {
        let profile = &mut self.profiles[profile_index];
        let frequency_field_width = text_edit_width_for_sample(ui, "0000000000");
        let pll_mult_field_width = text_edit_width_for_sample(ui, "0000");

        ui.group(|ui| {
            let group_inner_width = group_inner_width(ui, group_width);
            ui.set_min_width(group_inner_width);
            ui.set_width(group_inner_width);
            ui.set_max_width(group_inner_width);
            ui.heading(profile.title());

            egui::Grid::new(format!("profile_grid_{}", profile.profile_number))
                .num_columns(3)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    for (index, value) in profile.output_hz.iter_mut().enumerate() {
                        ui.label(format!("Output {}", index + 1));
                        ui.add_sized(
                            [frequency_field_width, ui.spacing().interact_size.y],
                            egui::TextEdit::singleline(value),
                        );
                        ui.label("Hz");
                        ui.end_row();
                    }

                    ui.add_enabled_ui(advanced_settings_enabled, |ui| {
                        ui.label("PLL mult");
                    });
                    ui.add_enabled_ui(advanced_settings_enabled, |ui| {
                        ui.add_sized(
                            [pll_mult_field_width, ui.spacing().interact_size.y],
                            egui::TextEdit::singleline(&mut profile.multiplier),
                        );
                    });
                    ui.label("");
                    ui.end_row();
                });
        });
    }
}

impl eframe::App for TokioEguiApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.sync_snapshot();
        let is_connected = self.snapshot.connected_port.is_some();
        let mut panel_left: f32 = 0.0;
        let mut panel_top: f32 = 0.0;
        let mut panel_right: f32 = 0.0;
        let mut panel_bottom: f32 = 0.0;
        let mut content_left: f32 = f32::INFINITY;
        let mut content_top: f32 = f32::INFINITY;
        let mut content_right: f32 = 0.0;
        let mut content_bottom: f32 = 0.0;

        egui::CentralPanel::default().show(ctx, |ui| {
            panel_left = ui.max_rect().left();
            panel_top = ui.max_rect().top();
            panel_right = ui.max_rect().right();
            panel_bottom = ui.max_rect().bottom();
            let profiles_panel_width = desired_profiles_panel_width(ui);
            let selected_port_text = selected_port_text(&self.snapshot, &self.selected_port);
            let port_combo_min_width =
                desired_port_combo_width(ui, &self.snapshot, &self.selected_port);
            let connection_panel_width = desired_connection_panel_width(ui, port_combo_min_width);
            let outer_panel_width = profiles_panel_width.max(connection_panel_width);

            let connection_group = ui.group(|ui| {
                let outer_panel_inner_width = group_inner_width(ui, outer_panel_width);
                ui.set_min_width(outer_panel_inner_width);
                ui.set_width(outer_panel_inner_width);
                ui.set_max_width(outer_panel_inner_width);
                let port_combo_width = ui.available_width().max(port_combo_min_width);

                ui.add_enabled_ui(!is_connected, |ui| {
                    egui::ComboBox::from_id_salt("port_select")
                        .width(port_combo_width)
                        .selected_text(selected_port_text.clone())
                        .show_ui(ui, |ui| {
                            for port in &self.snapshot.ports {
                                let label = if port.summary.is_empty() {
                                    port.port_name.clone()
                                } else {
                                    format!("{}  {}", port.port_name, port.summary)
                                };

                                ui.selectable_value(
                                    &mut self.selected_port,
                                    port.port_name.clone(),
                                    label,
                                );
                            }
                        });
                });
                ui.add_space(8.0);
                let button_widths = connection_button_widths(ui);
                let button_gap = distributed_inter_button_gap(ui.available_width(), &button_widths);

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_enabled_ui(!is_connected, |ui| {
                        if ui
                            .add_sized(
                                [button_widths[0], ui.spacing().interact_size.y],
                                egui::Button::new("Refresh ports"),
                            )
                            .clicked()
                        {
                            self.controller.refresh_ports();
                        }
                    });
                    ui.add_space(button_gap);
                    ui.add_enabled_ui(!is_connected, |ui| {
                        if ui
                            .add_sized(
                                [button_widths[1], ui.spacing().interact_size.y],
                                egui::Button::new("Connect"),
                            )
                            .clicked()
                        {
                            self.connect();
                        }
                    });
                    ui.add_space(button_gap);
                    ui.add_enabled_ui(is_connected, |ui| {
                        if ui
                            .add_sized(
                                [button_widths[2], ui.spacing().interact_size.y],
                                egui::Button::new("Disconnect"),
                            )
                            .clicked()
                        {
                            self.controller.disconnect();
                        }
                    });
                });
            });
            content_left = content_left.min(connection_group.response.rect.left());
            content_top = content_top.min(connection_group.response.rect.top());
            content_right = content_right.max(connection_group.response.rect.right());
            content_bottom = content_bottom.max(connection_group.response.rect.bottom());

            ui.add_space(10.0);

            let profiles_group = ui.group(|ui| {
                let outer_panel_inner_width = group_inner_width(ui, outer_panel_width);
                ui.set_min_width(outer_panel_inner_width);
                ui.set_width(outer_panel_inner_width);
                ui.set_max_width(outer_panel_inner_width);
                let profiles_scroll = egui::ScrollArea::vertical()
                    .id_salt("profiles_scroll")
                    .max_height(ui.available_height())
                    .show(ui, |ui| {
                        let ocxo_field_width = text_edit_width_for_sample(ui, "000000000");
                        let profile_editor_width = ui.available_width();

                        ui.add_enabled_ui(is_connected, |ui| {
                            self.render_profile_editor(
                                ui,
                                0,
                                self.advanced_settings_enabled,
                                profile_editor_width,
                            );
                        });
                        ui.add_space(10.0);
                        ui.add_enabled_ui(is_connected, |ui| {
                            self.render_profile_editor(
                                ui,
                                1,
                                self.advanced_settings_enabled,
                                profile_editor_width,
                            );
                        });

                        ui.add_space(10.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label("Profile to activate after write:");
                            ui.radio_value(&mut self.profile_to_load, 1, "Profile 1");
                            ui.radio_value(&mut self.profile_to_load, 2, "Profile 2");
                        });

                        ui.add_space(8.0);
                        ui.checkbox(
                            &mut self.advanced_settings_enabled,
                            "Enable advanced settings",
                        );
                        ui.add_space(8.0);

                        ui.add_enabled_ui(self.advanced_settings_enabled, |ui| {
                            ui.horizontal(|ui| {
                                ui.label("OCXO module");
                                ui.add_sized(
                                    [ocxo_field_width, ui.spacing().interact_size.y],
                                    egui::TextEdit::singleline(&mut self.ocxo_hz),
                                );
                                ui.label("Hz");
                            });
                        });

                        ui.add_space(8.0);
                        let button_widths = profile_action_button_widths(ui);
                        let button_gap =
                            distributed_inter_button_gap(ui.available_width(), &button_widths);
                        ui.horizontal_top(|ui| {
                            ui.spacing_mut().item_spacing.x = 0.0;
                            ui.add_enabled_ui(is_connected, |ui| {
                                if ui
                                    .add_sized(
                                        [button_widths[0], ui.spacing().interact_size.y],
                                        egui::Button::new("Read"),
                                    )
                                    .clicked()
                                {
                                    self.read_device_profiles();
                                }
                            });
                            ui.add_space(button_gap);
                            ui.add_enabled_ui(is_connected, |ui| {
                                if ui
                                    .add_sized(
                                        [button_widths[1], ui.spacing().interact_size.y],
                                        egui::Button::new("Save"),
                                    )
                                    .clicked()
                                {
                                    self.write_device_profiles();
                                }
                            });
                            ui.add_space(button_gap);
                            ui.add_enabled_ui(is_connected, |ui| {
                                if ui
                                    .add_sized(
                                        [button_widths[2], ui.spacing().interact_size.y],
                                        egui::Button::new("Reset to factory defaults"),
                                    )
                                    .clicked()
                                {
                                    self.show_factory_reset_confirm = true;
                                }
                            });
                        });
                    });

                content_right = content_right
                    .max(profiles_scroll.inner_rect.left() + profiles_scroll.content_size.x);
                content_bottom = content_bottom
                    .max(profiles_scroll.inner_rect.top() + profiles_scroll.content_size.y);
            });
            content_left = content_left.min(profiles_group.response.rect.left());
            content_top = content_top.min(profiles_group.response.rect.top());
            content_right = content_right.max(profiles_group.response.rect.right());
            content_bottom = content_bottom.max(profiles_group.response.rect.bottom());
        });

        self.fit_startup_window(
            ctx,
            panel_left,
            panel_top,
            panel_right,
            panel_bottom,
            content_left,
            content_top,
            content_right,
            content_bottom,
        );

        if self.show_factory_reset_confirm {
            let mut keep_open = self.show_factory_reset_confirm;
            let mut confirm_reset = false;
            let mut close_requested = false;

            egui::Window::new("Confirm reset")
                .collapsible(false)
                .resizable(false)
                .fixed_size(egui::vec2(288.0, 92.0))
                .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
                .open(&mut keep_open)
                .show(ctx, |ui| {
                    ui.with_layout(egui::Layout::top_down(egui::Align::Center), |ui| {
                        ui.label("Reset the device to factory defaults?");
                        ui.add_space(10.0);
                        ui.horizontal_centered(|ui| {
                            if ui.button("Cancel").clicked() {
                                close_requested = true;
                            }
                            if ui
                                .add_enabled(is_connected, egui::Button::new("Confirm reset"))
                                .clicked()
                            {
                                confirm_reset = true;
                            }
                        });
                    });
                });

            if close_requested || confirm_reset {
                keep_open = false;
            }

            self.show_factory_reset_confirm = keep_open;

            if confirm_reset {
                self.reset_device_to_factory_defaults();
            }
        }
    }
}

fn text_edit_width_for_sample(ui: &egui::Ui, sample: &str) -> f32 {
    text_width(ui, sample) + 24.0
}

fn text_width(ui: &egui::Ui, sample: &str) -> f32 {
    let font_id = egui::TextStyle::Body.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(sample.to_owned(), font_id, Color32::TRANSPARENT);

    galley.size().x
}

fn button_width(ui: &egui::Ui, label: &str) -> f32 {
    text_width(ui, label) + ui.spacing().button_padding.x * 2.0 + 12.0
}

fn checkbox_width(ui: &egui::Ui, label: &str) -> f32 {
    text_width(ui, label) + ui.spacing().icon_width + ui.spacing().item_spacing.x
}

fn radio_width(ui: &egui::Ui, label: &str) -> f32 {
    text_width(ui, label) + ui.spacing().icon_width + ui.spacing().item_spacing.x
}

fn combo_box_width_from_text_width(ui: &egui::Ui, text_width: f32) -> f32 {
    text_width + ui.spacing().button_padding.x * 2.0 + ui.spacing().icon_width + 20.0
}

fn selected_port_text(snapshot: &SerialSnapshot, selected_port: &str) -> String {
    snapshot
        .ports
        .iter()
        .find(|port| port.port_name == selected_port)
        .map(|port| port.port_name.clone())
        .unwrap_or_else(|| {
            if snapshot.ports.is_empty() {
                "No ports detected".to_owned()
            } else {
                selected_port.to_owned()
            }
        })
}

fn desired_port_combo_width(ui: &egui::Ui, snapshot: &SerialSnapshot, selected_port: &str) -> f32 {
    let mut widest_label = text_width(ui, &selected_port_text(snapshot, selected_port))
        .max(text_width(ui, "No ports detected"));

    for port in &snapshot.ports {
        widest_label = widest_label.max(text_width(ui, &port.port_name));
    }

    combo_box_width_from_text_width(ui, widest_label)
}

fn connection_button_widths(ui: &egui::Ui) -> [f32; 3] {
    [
        button_width(ui, "Refresh ports"),
        button_width(ui, "Connect"),
        button_width(ui, "Disconnect"),
    ]
}

fn profile_action_button_widths(ui: &egui::Ui) -> [f32; 3] {
    [
        button_width(ui, "Read"),
        button_width(ui, "Save"),
        button_width(ui, "Reset to factory defaults"),
    ]
}

fn distributed_inter_button_gap(available_width: f32, button_widths: &[f32]) -> f32 {
    let occupied_width: f32 = button_widths.iter().sum();

    let gap_count = button_widths.len().saturating_sub(1) as f32;
    if gap_count <= 0.0 {
        return 0.0;
    }

    ((available_width - occupied_width) / gap_count).max(0.0)
}

fn desired_connection_panel_width(ui: &egui::Ui, port_combo_width: f32) -> f32 {
    let group_margin_x = group_total_margin_x(ui);
    let spacing = ui.spacing().item_spacing.x;
    let buttons_row_width: f32 =
        connection_button_widths(ui).into_iter().sum::<f32>() + spacing * 2.0;
    let dropdown_row_width = port_combo_width;

    (buttons_row_width + group_margin_x).max(dropdown_row_width + group_margin_x)
}

fn desired_profiles_panel_width(ui: &egui::Ui) -> f32 {
    let group_margin_x = group_total_margin_x(ui);
    let spacing = ui.spacing().item_spacing.x;
    let frequency_field_width = text_edit_width_for_sample(ui, "0000000000");
    let pll_mult_field_width = text_edit_width_for_sample(ui, "0000");
    let ocxo_field_width = text_edit_width_for_sample(ui, "000000000");
    let hz_width = text_width(ui, "Hz");
    let widest_profile_label = ["Output 1", "Output 2", "Output 3", "PLL mult"]
        .into_iter()
        .map(|label| text_width(ui, label))
        .fold(0.0, f32::max);
    let profile_grid_width =
        (widest_profile_label + 12.0 + frequency_field_width + 12.0 + hz_width)
            .max(widest_profile_label + 12.0 + pll_mult_field_width);
    let profile_group_width = profile_grid_width + group_margin_x;
    let selector_width = text_width(ui, "Profile to activate after write:")
        + spacing
        + radio_width(ui, "Profile 1")
        + spacing
        + radio_width(ui, "Profile 2");
    let advanced_settings_width = checkbox_width(ui, "Enable advanced settings");
    let ocxo_row_width =
        text_width(ui, "OCXO module") + spacing + ocxo_field_width + spacing + hz_width;
    let buttons_width: f32 =
        profile_action_button_widths(ui).into_iter().sum::<f32>() + spacing * 2.0;

    profile_group_width
        .max(selector_width)
        .max(advanced_settings_width)
        .max(ocxo_row_width)
        .max(buttons_width)
        + group_margin_x
}

fn group_total_margin_x(ui: &egui::Ui) -> f32 {
    egui::Frame::group(ui.style()).total_margin().sum().x
}

fn group_inner_width(ui: &egui::Ui, total_width: f32) -> f32 {
    (total_width - group_total_margin_x(ui)).max(0.0)
}

fn append_multiplier_poke_commands(
    commands: &mut Vec<String>,
    profile_number: u8,
    multiplier: u16,
) {
    let profile_base =
        EEPROM_PROFILE_BLOCK_START + (profile_number - 1) * EEPROM_PROFILE_BLOCK_SIZE;

    append_poke_byte(
        commands,
        profile_base + EEPROM_MULTIPLIER_OFFSET,
        (multiplier >> 4) as u8,
    );
    append_poke_byte(
        commands,
        profile_base + EEPROM_MULTIPLIER_OFFSET + 1,
        (multiplier << 4) as u8,
    );
    append_poke_byte(commands, profile_base + EEPROM_MULTIPLIER_OFFSET + 2, 0);
    append_poke_byte(commands, profile_base + EEPROM_MULTIPLIER_OFFSET + 3, 0);
    append_poke_byte(commands, profile_base + EEPROM_MULTIPLIER_OFFSET + 4, 0);
}

fn append_poke_byte(commands: &mut Vec<String>, address: u8, data: u8) {
    commands.push(format!("poke {address:02X} {data:02X}"));
}

fn configure_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::light();
    visuals.panel_fill = Color32::from_rgb(247, 244, 236);
    visuals.extreme_bg_color = Color32::from_rgb(236, 231, 220);
    visuals.faint_bg_color = Color32::from_rgb(239, 234, 225);
    visuals.selection.bg_fill = Color32::from_rgb(184, 108, 48);
    visuals.selection.stroke.color = Color32::from_rgb(252, 247, 240);
    visuals.widgets.active.bg_fill = Color32::from_rgb(184, 108, 48);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(214, 144, 92);
    visuals.widgets.open.bg_fill = Color32::from_rgb(225, 214, 198);
    visuals.window_fill = Color32::from_rgb(252, 250, 245);
    visuals.hyperlink_color = Color32::from_rgb(32, 94, 140);

    let mut style = (*ctx.style()).clone();
    style.visuals = visuals;
    style.spacing.item_spacing = egui::vec2(10.0, 10.0);
    style.spacing.button_padding = egui::vec2(12.0, 8.0);

    ctx.set_style(style);
}
