//! Render typed metadata blocks into interactive iced widgets.

use super::super::{Action, Badge, Block, Dashboard, Input, Message, SettingsSection, Tab, style};
use super::canvas::{Chart, NavIcon};
use super::chrome::page_description;
use crate::state::Confirmation;
use iced::{
    Element, Length, Theme,
    widget::{self, Space, button, column, container, row, text, text_editor, text_input, tooltip},
};
use zeroize::Zeroizing;

// Columns share one table width instead of forcing a horizontal scroller. The local
// reason column gets the most space and a smaller size so the longest reason fits.
const ACTIVITY_COLUMN_PORTIONS: [u16; 7] = [100, 115, 140, 100, 115, 48, 265];
const ACTIVITY_CRATE_COLUMN: usize = 1;
const ACTIVITY_REASON_COLUMN: usize = 6;
const ACTIVITY_CELL_HEIGHT: f32 = 32.;
const ACTIVITY_CELL_PADDING: iced::Padding = iced::Padding::new(5.);
pub(in crate::dashboard) const ACTIVITY_REASON_SIZE: f32 = 10.;

impl Dashboard {
    pub(in crate::dashboard) fn render_blocks<'a>(
        &'a self,
        blocks: &'a [Block],
        dialog: bool,
    ) -> Element<'a, Message> {
        self.render_blocks_at(blocks, dialog, 0)
    }

    pub(in crate::dashboard) fn render_blocks_at<'a>(
        &'a self,
        blocks: &'a [Block],
        dialog: bool,
        first_index: usize,
    ) -> Element<'a, Message> {
        let mut content = column![].spacing(16).width(Length::Fill);
        let mut section = column![].spacing(12).width(Length::Fill);
        let mut section_len = 0;
        let mut section_role = None;
        let mut table = None;
        let mut row_header = None;
        let mut repository_name: Option<Element<'a, Message>> = None;
        let mut repository_open = true;
        for (offset, block) in blocks.iter().enumerate() {
            // Split Settings header/body views still address the original metadata blocks.
            let index = first_index + offset;
            if !matches!(block, Block::JobRow { .. } | Block::ActivitySpacer { .. })
                && let Some(rows) = table.take()
            {
                section = section.push(super::activity_table::pass_wheel(rows));
            }
            if matches!(block, Block::Buttons(actions) if matches!(actions.first(), Some((_,Action::Repository(_, super::super::RepositoryAction::RouteEnable(_)),_))))
                && !repository_open
            {
                continue;
            }
            let heading = matches!(block, Block::Text { size, .. } if *size == 20.);
            if !dialog && index > 0 && (heading || matches!(block, Block::Chart)) && section_len > 0
            {
                content = content.push(
                    container(section)
                        .padding(20)
                        .width(Length::Fill)
                        .style(move |theme| style::machine_card(theme, section_role)),
                );
                section = column![].spacing(12).width(Length::Fill);
                section_len = 0;
                section_role = None;
            }
            let interactive = dialog || self.state.dialog.is_none();
            let element: Element<'a, Message> = match block {
                Block::Text {
                    content,
                    size,
                    height,
                    success,
                } => {
                    let mut editor = text_editor(content)
                        .size(if index == 0 {
                            style::TITLE_SIZE
                        } else if heading {
                            style::HEADING_SIZE
                        } else {
                            *size
                        })
                        .font(if heading || *size == style::SUBHEADING_SIZE {
                            style::HEADING
                        } else {
                            style::BODY
                        })
                        .height(if *height == 0. {
                            Length::Shrink
                        } else {
                            Length::Fixed(*height)
                        })
                        .style(move |theme: &Theme, status| text_editor::Style {
                            value: if *success {
                                style::colors(theme).success
                            } else {
                                style::colors(theme).text
                            },
                            ..style::metadata(theme, status)
                        });
                    if interactive {
                        editor = editor.on_action(move |action| Message::Text(index, action));
                    }
                    if index == 0 && !dialog {
                        row![
                            widget::canvas(NavIcon(self.state.tab, true))
                                .width(24)
                                .height(24),
                            editor
                        ]
                        .spacing(10)
                        .align_y(iced::Alignment::Center)
                        .into()
                    } else {
                        editor.into()
                    }
                }
                Block::NoteWithTooltip(label, explanation) => tooltip(
                    text(label).size(style::BODY_SIZE).font(style::BODY),
                    text(*explanation).size(style::BODY_SIZE),
                    tooltip::Position::Bottom,
                )
                .into(),
                Block::InviteAddresses(addresses) => {
                    let mut items = widget::Column::new().spacing(6);
                    for (choice, address) in addresses.iter().enumerate() {
                        let selected = self.address.trim() == address;
                        let label = if selected {
                            format!("Selected · {address}")
                        } else {
                            address.clone()
                        };
                        let mut control =
                            button(text(label).size(style::LABEL_SIZE).font(style::LABEL))
                                .width(Length::Fill)
                                .padding([8, 12])
                                .style(move |theme, status| {
                                    style::control(theme, status, style::Role::Choice(selected))
                                });
                        let message = (!self.state.busy && interactive)
                            .then_some(Message::Act(Action::UseInviteAddress(choice)));
                        if let Some(message) = &message {
                            control = control.on_press(message.clone());
                        }
                        items = items.push(super::super::keyboard_button::wrap(
                            control,
                            format!("invite-choice-{choice}"),
                            message,
                        ));
                    }
                    items.into()
                }
                Block::SettingsNavigation => {
                    let mut tabs = row![].spacing(6);
                    for section in SettingsSection::ALL {
                        let selected = self.settings_section == section;
                        let message =
                            interactive.then_some(Message::Act(Action::SettingsSection(section)));
                        let mut control = button(
                            text(section.label())
                                .size(style::LABEL_SIZE)
                                .font(style::LABEL),
                        )
                        .padding([9, 12])
                        .style(move |theme, status| {
                            style::control(theme, status, style::Role::Navigation(selected))
                        });
                        if let Some(message) = &message {
                            control = control.on_press(message.clone());
                        }
                        tabs = tabs.push(super::super::keyboard_button::wrap(
                            control,
                            format!("settings-nav-{}", section.label()),
                            message,
                        ));
                    }
                    tabs.wrap().vertical_spacing(8).into()
                }
                Block::RepositoryRow {
                    index: repo,
                    expanded,
                } => {
                    repository_open = *expanded;
                    let message =
                        interactive.then_some(Message::Act(Action::ToggleRepository(*repo)));
                    let mut control = button(
                        text(if *expanded { "Close" } else { "Actions" })
                            .size(style::LABEL_SIZE)
                            .font(style::LABEL),
                    )
                    .padding([6, 10])
                    .style(|theme, status| style::control(theme, status, style::Role::Secondary));
                    if let Some(action) = &message {
                        control = control.on_press(action.clone());
                    }
                    row_header = Some(super::super::keyboard_button::wrap(
                        control,
                        format!("repository-actions-{repo}"),
                        message,
                    ));
                    widget::rule::horizontal(1).into()
                }
                Block::Badges(labels) => {
                    let mut badges = row![].spacing(8);
                    for badge in labels {
                        let role = match badge {
                            Badge::Farm(role) => {
                                section_role = Some(*role);
                                Some(*role)
                            }
                            Badge::Local(_) | Badge::Status(..) => None,
                        };
                        badges = badges.push(
                            container(
                                text(badge.label())
                                    .size(style::CAPTION_SIZE)
                                    .font(style::LABEL),
                            )
                            .padding([5, 9])
                            .style(move |theme: &Theme| {
                                let c = style::colors(theme);
                                let (fill, mut foreground, outline) = role
                                    .map_or((c.surface, c.text, c.line), |role| {
                                        style::machine_colors(theme, role)
                                    });
                                let (fill, outline) = if matches!(badge, Badge::Local(_)) {
                                    (c.accent_soft, c.accent)
                                } else {
                                    (fill, outline)
                                };
                                if let Badge::Status(_, tone) = badge {
                                    foreground = super::machines::tone_color(theme, *tone);
                                }
                                container::Style {
                                    text_color: Some(foreground),
                                    background: Some(fill.into()),
                                    border: iced::Border {
                                        color: outline,
                                        width: 1.,
                                        radius: 6.into(),
                                    },
                                    ..Default::default()
                                }
                            }),
                        );
                    }
                    badges.wrap().vertical_spacing(6).into()
                }
                Block::ActivityFilters => self.activity_filters(interactive),
                Block::ActivityPagination(summary) => {
                    let mut editor = text_editor(summary)
                        .size(style::BODY_SIZE)
                        .font(style::BODY)
                        .height(Length::Shrink)
                        .style(style::metadata);
                    if interactive {
                        editor = editor.on_action(move |action| Message::Text(index, action));
                    }
                    row![editor, self.activity_page_size(interactive)]
                        .spacing(12)
                        .align_y(iced::Alignment::Center)
                        .into()
                }
                Block::Buttons(actions) | Block::ButtonsWithTooltip(actions, _) => {
                    let tooltip_text = match block {
                        Block::ButtonsWithTooltip(_, tooltip) => Some(*tooltip),
                        _ => None,
                    };
                    let mut items = widget::Row::new().spacing(6);
                    for (button_index, (label, action, enabled)) in actions.iter().enumerate() {
                        let label_text = text(*label).size(style::LABEL_SIZE).font(style::LABEL);
                        let button_content: Element<'a, Message> =
                            if let Action::Accent(choice) = action {
                                let choice = *choice;
                                row![
                                    container(Space::new().width(14).height(14)).style(
                                        move |theme: &Theme| {
                                            let dark = theme.palette().background.r < 0.5;
                                            container::Style {
                                                background: Some(
                                                    style::accent_colors(choice, dark).0.into(),
                                                ),
                                                border: iced::Border {
                                                    radius: 7.into(),
                                                    ..Default::default()
                                                },
                                                ..Default::default()
                                            }
                                        }
                                    ),
                                    label_text
                                ]
                                .spacing(7)
                                .align_y(iced::Alignment::Center)
                                .into()
                            } else if matches!(action, Action::ActivityPage(_)) {
                                container(
                                    text(if *label == "Previous page" {
                                        "‹"
                                    } else {
                                        "›"
                                    })
                                    .size(24)
                                    .line_height(1.)
                                    .font(style::BODY),
                                )
                                .center_x(Length::Fill)
                                .center_y(Length::Fill)
                                .into()
                            } else {
                                label_text.into()
                            };
                        let mut control = button(button_content).padding([8, 12]);
                        if matches!(action, Action::Accent(_)) {
                            control = control.width(112);
                        }
                        if matches!(action, Action::ActivityPage(_)) {
                            control = control.width(36).height(36).padding(0);
                        }
                        let selected = match action {
                            Action::RepositoryFilter(filter) => *filter == self.repository_filter,
                            Action::Theme(choice) => *choice == self.state.theme,
                            Action::Accent(choice) => *choice == self.state.accent,
                            Action::CacheMode(mode) => *mode == self.cache_mode,
                            Action::ProcMacroPolicy(policy) => self
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.settings.proc_macro_policy == *policy),
                            Action::BuildMode(mode) => self
                                .state
                                .snapshot
                                .as_ref()
                                .is_some_and(|s| s.settings.build_mode() == *mode),
                            _ => false,
                        };
                        let role = match action {
                            Action::Confirm(Confirmation::RepositoryTest(_, _)) => {
                                style::Role::Secondary
                            }
                            Action::RepositoryFilter(_)
                            | Action::Theme(_)
                            | Action::Accent(_)
                            | Action::CacheMode(_)
                            | Action::BuildMode(_)
                            | Action::ProcMacroPolicy(_) => style::Role::Choice(selected),
                            Action::Confirm(
                                Confirmation::RouteInstall(true) | Confirmation::Startup(true),
                            ) => style::Role::Primary,
                            Action::Confirm(_)
                            | Action::RouteEnable(false)
                            | Action::Repository(
                                _,
                                super::super::RepositoryAction::RouteEnable(false),
                            )
                            | Action::JoinFarm => style::Role::Danger,
                            Action::Diagnostics if self.selected_repository().is_some() => {
                                style::Role::Primary
                            }
                            Action::Maintenance
                            | Action::GenerateInvite
                            | Action::ApplyCapacity
                            | Action::ApplyCacheSettings
                            | Action::ApplyRemoteBuildSettings
                            | Action::RouteRemote
                            | Action::RouteEnable(true)
                            | Action::Repository(
                                _,
                                super::super::RepositoryAction::RouteEnable(true),
                            )
                            | Action::Invite => style::Role::Primary,
                            _ => style::Role::Secondary,
                        };
                        control =
                            control.style(move |theme, status| style::control(theme, status, role));
                        let message = (*enabled && (dialog || self.state.dialog.is_none()))
                            .then_some(Message::Act(*action));
                        if let Some(message) = &message {
                            control = control.on_press(message.clone());
                        }
                        let control = super::super::keyboard_button::wrap(
                            control,
                            format!(
                                "{dialog}-{}-{index}-{button_index}-{label}",
                                self.state.tab.title()
                            ),
                            message,
                        );
                        let control: Element<'a, Message> =
                            if matches!(action, Action::ActivityPage(_)) {
                                tooltip(
                                    control,
                                    text(*label).size(style::CAPTION_SIZE).font(style::BODY),
                                    tooltip::Position::Bottom,
                                )
                                .padding(8)
                                .style(style::card)
                                .into()
                            } else if let Some(tooltip_text) = tooltip_text {
                                tooltip(
                                    control,
                                    text(tooltip_text)
                                        .size(style::CAPTION_SIZE)
                                        .font(style::BODY)
                                        .width(360),
                                    tooltip::Position::Bottom,
                                )
                                .padding(8)
                                .style(style::card)
                                .into()
                            } else {
                                control
                            };
                        items = items.push(control);
                    }
                    items.wrap().vertical_spacing(8).into()
                }
                Block::Checkbox { .. } | Block::CheckboxWithTooltip { .. } => {
                    let (label, checked, action, enabled, tooltip_text) = match block {
                        Block::Checkbox {
                            label,
                            checked,
                            action,
                            enabled,
                        } => (*label, *checked, *action, *enabled, None),
                        Block::CheckboxWithTooltip {
                            label,
                            checked,
                            action,
                            enabled,
                            tooltip,
                        } => (*label, *checked, *action, *enabled, Some(*tooltip)),
                        _ => unreachable!(),
                    };
                    let mut control = widget::checkbox(checked)
                        .label(label)
                        .size(18)
                        .text_size(style::BODY_SIZE)
                        .font(style::BODY);
                    let message = (enabled && interactive).then_some(Message::Act(action));
                    if let Some(message) = message.clone() {
                        control = control.on_toggle(move |_| message.clone());
                    }
                    let control =
                        super::super::keyboard_button::wrap(control, label.into(), message);
                    if let Some(tooltip_text) = tooltip_text {
                        tooltip(
                            control,
                            text(tooltip_text)
                                .size(style::CAPTION_SIZE)
                                .font(style::BODY)
                                .width(360),
                            tooltip::Position::Bottom,
                        )
                        .padding(8)
                        .style(style::card)
                        .into()
                    } else {
                        control
                    }
                }
                Block::CapacityInputs => {
                    static CPU_COUNTS: std::sync::OnceLock<(Option<usize>, usize)> =
                        std::sync::OnceLock::new();
                    let (cores, threads) = CPU_COUNTS.get_or_init(|| {
                        let mut system = sysinfo::System::new();
                        system.refresh_cpu_all();
                        (system.physical_core_count(), system.cpus().len())
                    });
                    let cores = cores.map_or_else(|| "unknown".to_string(), |n| n.to_string());
                    let count = format!("System: {cores} cores · {threads} threads");
                    let help = "Recommended serving and local slots: available logical CPU threads ÷ 2, rounded down (minimum 1, maximum 128).";
                    let slots = [
                        (Input::ServingSlots, "Serving slots", "serving-slots"),
                        (Input::LocalSlots, "Local slots", "local-slots"),
                    ];
                    let mut inputs = row![].spacing(12);
                    for (input, label, id) in slots {
                        let snapshot = self.state.snapshot.as_ref();
                        let default = snapshot
                            .map(|s| {
                                if matches!(input, Input::ServingSlots) {
                                    s.settings.slots
                                } else {
                                    s.settings.local_slots
                                }
                            })
                            .unwrap_or_default()
                            .to_string();
                        let value = if matches!(input, Input::ServingSlots) {
                            self.serving_slots.as_deref()
                        } else {
                            self.local_slots.as_deref()
                        }
                        .unwrap_or(&default);
                        let mut editor = text_input(input.placeholder(label), value)
                            .size(style::BODY_SIZE)
                            .padding([10, 12])
                            .style(style::input)
                            .id(iced::widget::Id::from(id));
                        if !self.state.busy && interactive {
                            editor =
                                editor.on_input(move |s| Message::Input(input, Zeroizing::new(s)));
                        }
                        inputs = inputs.push(
                            column![
                                text(label).size(style::CAPTION_SIZE).style(|theme| {
                                    widget::text::Style {
                                        color: Some(style::colors(theme).muted),
                                    }
                                }),
                                editor
                            ]
                            .spacing(6)
                            .width(Length::Fill),
                        );
                    }
                    column![
                        tooltip(
                            text(count).size(style::CAPTION_SIZE),
                            text(help).size(style::CAPTION_SIZE),
                            tooltip::Position::Bottom
                        )
                        .padding(8)
                        .style(style::card),
                        inputs
                    ]
                    .spacing(12)
                    .into()
                }
                Block::CoordinatorPicker(peers) => {
                    let selected = peers
                        .iter()
                        .find(|peer| self.state.coordinator == Some(peer.id))
                        .cloned();
                    let options = if self.state.busy || !interactive {
                        &[][..]
                    } else {
                        peers.as_slice()
                    };
                    widget::pick_list(options, selected, |peer| {
                        Message::Act(Action::SelectCoordinator(peer.id))
                    })
                    .placeholder("Choose a coordinator to check")
                    .text_size(style::BODY_SIZE)
                    .font(style::BODY)
                    .padding([10, 12])
                    .width(Length::Fill)
                    .style(style::dropdown)
                    .menu_style(style::dropdown_menu)
                    .into()
                }
                Block::Input(input, placeholder) => {
                    let (value, id) = match input {
                        Input::CacheResultsLimit => (
                            self.cache_settings.results.as_deref().unwrap_or(""),
                            "cache-results-limit".into(),
                        ),
                        Input::CacheInputsLimit => (
                            self.cache_settings.inputs.as_deref().unwrap_or(""),
                            "cache-inputs-limit".into(),
                        ),
                        Input::CacheMaxAge => (
                            self.cache_settings.age.as_deref().unwrap_or(""),
                            "cache-max-age".into(),
                        ),
                        Input::ServingSlots => (
                            self.serving_slots.as_deref().unwrap_or(""),
                            "serving-slots".into(),
                        ),
                        Input::LocalSlots => (
                            self.local_slots.as_deref().unwrap_or(""),
                            "local-slots".into(),
                        ),
                        Input::Project => (self.project.as_str(), "project".into()),
                        Input::CachePath => (self.cache_destination.as_str(), "cache-path".into()),
                        Input::Search => (self.search.as_str(), "search".into()),
                        Input::Name => (self.name.as_str(), "machine-name".into()),
                        Input::Address => (self.address.as_str(), "invite-address".into()),
                        Input::Code => (
                            self.code.as_str(),
                            format!("join-code-{}", self.code_generation),
                        ),
                    };
                    let default_value = self
                        .state
                        .snapshot
                        .as_ref()
                        .map(|s| match input {
                            Input::CacheResultsLimit => s.settings.cache_entries_max_gb.to_string(),
                            Input::CacheInputsLimit => s.settings.cache_max_gb.to_string(),
                            Input::CacheMaxAge => s.settings.cache_max_age_days.to_string(),
                            Input::ServingSlots => s.settings.slots.to_string(),
                            Input::LocalSlots => s.settings.local_slots.to_string(),
                            _ => String::new(),
                        })
                        .unwrap_or_default();
                    let value = match input {
                        Input::ServingSlots if self.serving_slots.is_none() => {
                            default_value.as_str()
                        }
                        Input::LocalSlots if self.local_slots.is_none() => default_value.as_str(),
                        Input::CacheResultsLimit if self.cache_settings.results.is_none() => {
                            default_value.as_str()
                        }
                        Input::CacheInputsLimit if self.cache_settings.inputs.is_none() => {
                            default_value.as_str()
                        }
                        Input::CacheMaxAge if self.cache_settings.age.is_none() => {
                            default_value.as_str()
                        }
                        _ => value,
                    };
                    let mut editor = text_input(input.placeholder(placeholder), value)
                        .size(style::BODY_SIZE)
                        .padding([10, 12])
                        .style(style::input)
                        .id(iced::widget::Id::from(id))
                        .secure(matches!(input, Input::Code));
                    let input = *input;
                    if (!self.state.busy || matches!(input, Input::Search))
                        && (dialog || self.state.dialog.is_none())
                    {
                        editor = editor.on_input(move |s| Message::Input(input, Zeroizing::new(s)));
                        if matches!(input, Input::Project) && self.selected_repository().is_some() {
                            editor = editor.on_submit(Message::Act(Action::Diagnostics));
                        } else if matches!(input, Input::Name | Input::Code) {
                            editor = editor.on_submit(Message::Act(Action::Submit));
                        }
                    }
                    column![
                        text(*placeholder).size(style::CAPTION_SIZE).style(|theme| {
                            widget::text::Style {
                                color: Some(style::colors(theme).muted),
                            }
                        }),
                        editor
                    ]
                    .spacing(6)
                    .into()
                }
                Block::FarmMap(machines) => super::farm_map::view(machines),
                Block::MachineMetrics(metrics) => super::machines::metrics(metrics),
                Block::MachineTest(test) => super::machines::test(test, interactive),
                Block::LocalDecisions(decisions) => {
                    let header = row![
                        text("REASON").width(Length::FillPortion(21)),
                        text("COUNT").width(Length::FillPortion(9)),
                        text("CATEGORY").width(Length::FillPortion(20)),
                        text("EXPLANATION & NEXT STEP").width(Length::FillPortion(50)),
                    ]
                    .spacing(12);
                    let mut table =
                        column![container(header).padding([10, 12]).style(|theme: &Theme| {
                            container::Style {
                                background: Some(style::colors(theme).secondary_soft.into()),
                                text_color: Some(style::colors(theme).muted),
                                ..Default::default()
                            }
                        })]
                        .width(Length::Fill);
                    for decision in decisions {
                        let cells = row![
                            text(&decision.reason)
                                .size(style::BODY_SIZE)
                                .font(style::HEADING)
                                .wrapping(widget::text::Wrapping::WordOrGlyph)
                                .width(Length::FillPortion(21)),
                            text(decision.count.to_string())
                                .size(style::BODY_SIZE)
                                .font(style::HEADING)
                                .width(Length::FillPortion(9)),
                            text(decision.guidance.kind.label())
                                .size(style::CAPTION_SIZE)
                                .font(style::LABEL)
                                .style(|theme: &Theme| widget::text::Style {
                                    color: Some(style::colors(theme).accent),
                                })
                                .width(Length::FillPortion(20)),
                            column![
                                text(decision.guidance.explanation).size(style::BODY_SIZE),
                                text(format!("Next: {}", decision.guidance.next_step))
                                    .size(style::BODY_SIZE),
                            ]
                            .spacing(6)
                            .width(Length::FillPortion(50)),
                        ]
                        .spacing(12);
                        table = table.push(
                            container(cells)
                                .padding([12, 12])
                                .width(Length::Fill)
                                .style(|theme: &Theme| container::Style {
                                    border: iced::Border {
                                        color: style::colors(theme).line,
                                        width: 1.,
                                        radius: 0.0.into(),
                                    },
                                    ..Default::default()
                                }),
                        );
                    }
                    table.into()
                }
                Block::CompileChart(chart) => super::compile_chart::view(chart),
                Block::Chart => {
                    let bins = self.state.job_history.bins(self.state.sampled_at);
                    let current = bins.last().copied().flatten();
                    let mut legend = row![].spacing(12);
                    for (label, count, series) in [
                        ("Local", current.map(|c| c.local), style::Series::Local),
                        (
                            "Delegated",
                            current.map(|c| c.remote),
                            style::Series::Delegated,
                        ),
                        (
                            "Serving",
                            current.map(|c| c.serving),
                            style::Series::Serving,
                        ),
                    ] {
                        legend = legend.push(
                            row![
                                container(Space::new().width(7).height(7)).style(move |theme| {
                                    container::Style {
                                        background: Some(series.color(style::colors(theme)).into()),
                                        border: iced::Border {
                                            radius: 2.into(),
                                            ..Default::default()
                                        },
                                        ..Default::default()
                                    }
                                }),
                                text(format!(
                                    "{label}: {}",
                                    count.map_or_else(|| "—".into(), |n| n.to_string())
                                ))
                                .size(style::CAPTION_SIZE)
                                .style(|theme| {
                                    widget::text::Style {
                                        color: Some(style::colors(theme).muted),
                                    }
                                })
                            ]
                            .spacing(5)
                            .align_y(iced::Alignment::Center),
                        );
                    }
                    column![
                        text(if current.is_some() {
                            if self.state.snapshot.as_ref().is_some_and(|snapshot| {
                                crabfarm::status::counter_value(
                                    &snapshot.counters,
                                    "running_history.count",
                                )
                                .is_some()
                            }) {
                                "Running jobs · peak per 3 s"
                            } else {
                                "Running jobs · sampled"
                            }
                        } else {
                            "Running jobs · no live status"
                        })
                        .size(style::HEADING_SIZE)
                        .font(style::HEADING),
                        legend.wrap().vertical_spacing(6),
                        widget::canvas(Chart(bins)).width(Length::Fill).height(96),
                        row![
                            text("3 min ago").size(style::CAPTION_SIZE),
                            Space::new().width(Length::Fill),
                            text("Now").size(style::CAPTION_SIZE)
                        ]
                    ]
                    .spacing(8)
                    .into()
                }
                Block::Secret => text(if self.state.reveal {
                    self.state.invite.as_str()
                } else {
                    "••••••••••••••••••••••••"
                })
                .size(style::BODY_SIZE)
                .wrapping(iced::widget::text::Wrapping::WordOrGlyph)
                .into(),
                Block::ActivitySpacer { height } => {
                    table = Some(
                        table
                            .take()
                            .unwrap_or_else(|| widget::Column::new().spacing(4).width(Length::Fill))
                            .push(Space::new().height(Length::Fixed(*height))),
                    );
                    section_len += 1;
                    continue;
                }
                Block::JobRow {
                    id,
                    cells,
                    started_at,
                } => {
                    let header = id.is_none();
                    let highlight = id.map_or(Default::default(), |id| {
                        self.activity_highlights.highlight(id)
                    });
                    let mut cells_row = row![].spacing(4).width(Length::Fill);
                    for (cell, (value, portion)) in
                        cells.iter().zip(ACTIVITY_COLUMN_PORTIONS).enumerate()
                    {
                        // iced mutably borrows Content while drawing the editor.
                        // Style callbacks must capture metadata, never read Content.
                        let succeeded = !header && cell == 3 && value.text() == "Succeeded";
                        let failed = !header
                            && cell == 3
                            && matches!(value.text().as_str(), "Failed" | "Disconnected");
                        let size = if cell == ACTIVITY_REASON_COLUMN && !header {
                            ACTIVITY_REASON_SIZE
                        } else {
                            style::CAPTION_SIZE
                        };
                        let mut editor = text_editor(value)
                            .size(size)
                            .font(if header { style::HEADING } else { style::BODY })
                            .padding(ACTIVITY_CELL_PADDING)
                            .style(move |theme, status| text_editor::Style {
                                value: if failed {
                                    style::colors(theme).danger
                                } else if succeeded {
                                    style::colors(theme).success
                                } else {
                                    style::colors(theme).text
                                },
                                ..style::metadata(theme, status)
                            });
                        editor = if !header && cell == ACTIVITY_CRATE_COLUMN {
                            // Shrink layout adds padding to the minimum text height.
                            editor
                                .min_height(ACTIVITY_CELL_HEIGHT - ACTIVITY_CELL_PADDING.y())
                                .wrapping(widget::text::Wrapping::WordOrGlyph)
                        } else {
                            editor.height(ACTIVITY_CELL_HEIGHT)
                        };
                        if interactive {
                            editor = editor.on_action(move |a| Message::Cell(index, cell, a));
                        }
                        let cell_element: Element<'a, Message> =
                            container(editor).width(Length::FillPortion(portion)).into();
                        let cell_element: Element<'a, Message> = if cell == 4
                            && let Some(timestamp) = started_at
                        {
                            tooltip(
                                cell_element,
                                text(timestamp).size(style::CAPTION_SIZE).font(style::BODY),
                                tooltip::Position::Bottom,
                            )
                            .padding(8)
                            .style(style::card)
                            .into()
                        } else {
                            cell_element
                        };
                        cells_row = cells_row.push(cell_element);
                    }
                    let row = container(cells_row)
                        .width(Length::Fill)
                        .style(move |theme| {
                            let colors = style::colors(theme);
                            use super::super::activity_highlights::Highlight;
                            let tint = match highlight {
                                Highlight::Success => Some(colors.success),
                                Highlight::Arrival => Some(colors.arrival),
                                Highlight::None => None,
                            };
                            container::Style {
                                background: if header {
                                    Some(colors.sidebar.into())
                                } else {
                                    tint.map(|color| color.scale_alpha(0.16).into())
                                },
                                border: iced::Border {
                                    color: tint.map_or(iced::Color::TRANSPARENT, |color| {
                                        color.scale_alpha(0.45)
                                    }),
                                    width: if header { 0. } else { 1. },
                                    radius: 4.into(),
                                },
                                ..Default::default()
                            }
                        });
                    table = Some(
                        table
                            .take()
                            .unwrap_or_else(|| widget::Column::new().spacing(4).width(Length::Fill))
                            .push(row),
                    );
                    section_len += 1;
                    continue;
                }
            };
            // Keep the name selectable and let it wrap independently of the controls.
            if row_header.is_some() && matches!(block, Block::Text { .. }) {
                repository_name = Some(element);
                continue;
            }
            let element = if matches!(block, Block::Badges(_))
                && let (Some(name), Some(control)) = (repository_name.take(), row_header.take())
            {
                row![container(name).width(Length::Fill), element, control]
                    .spacing(8)
                    .align_y(iced::Alignment::Center)
                    .into()
            } else {
                element
            };
            if index == 0 {
                content = content.push(element);
                if !dialog && self.state.tab != Tab::Settings {
                    content = content.push(
                        text(page_description(self.state.tab))
                            .size(style::LABEL_SIZE)
                            .style(|theme| widget::text::Style {
                                color: Some(style::colors(theme).muted),
                            }),
                    );
                }
            } else if matches!(block, Block::SettingsNavigation) {
                content = content.push(element);
            } else {
                section = section.push(element);
                section_len += 1;
            }
        }
        if let Some(rows) = table {
            section = section.push(super::activity_table::pass_wheel(rows));
        }
        if section_len > 0 {
            let section: Element<'a, Message> = if dialog {
                section.into()
            } else {
                container(section)
                    .padding(20)
                    .width(Length::Fill)
                    .style(move |theme| style::machine_card(theme, section_role))
                    .into()
            };
            content = content.push(section);
        }
        content.into()
    }
}
