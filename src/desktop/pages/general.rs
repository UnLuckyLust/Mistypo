use super::super::{
  Appearance, Context, Div, Locale, Setting, SettingsView, div, paragraph, theme, tr,
};
use gpui_kit::{ParentElement, Styled};
use std::sync::atomic::Ordering::Relaxed;

impl SettingsView {
  pub(in super::super) fn general_page(
    &self,
    panel: Div,
    he: bool,
    rtl: bool,
    p: &theme::Palette,
    cx: &mut Context<Self>,
  ) -> Div {
    let cfg = self.cfg.borrow();
    let enabled = cfg.controls.enabled.load(Relaxed);
    let switch = cfg.controls.switch.load(Relaxed);
    let startup = cfg.startup;
    let close_to_tray = cfg.close_to_tray;
    let open_on_startup = cfg.open_settings_on_startup;
    let system_accent = cfg.system_accent;
    let appearance = cfg.appearance;
    let lang = cfg.language.clone();
    drop(cfg);
    let border = theme::color(p.border);
    let mut languages = vec![(
      tr(he, "common.system"),
      Setting::Interface("auto"),
      Locale::from_code(&lang).is_none(),
    )];
    languages.extend(Locale::ALL.into_iter().map(|locale| {
      (
        locale.name(),
        Setting::Interface(locale.code()),
        lang == locale.code(),
      )
    }));
    let appearances = Appearance::ALL
      .into_iter()
      .map(|choice| {
        (
          tr(he, choice.label_key()),
          Setting::Appearance(choice),
          choice == appearance,
        )
      })
      .collect();
    let sep = || div().border_t_1().border_color(border);
    panel
      .child(self.setting_switch(
        "enabled",
        tr(he, "general.enabled"),
        enabled,
        Setting::Enabled,
        rtl,
        cx,
      ))
      .child(sep().child(self.setting_switch(
        "switch-layout",
        tr(he, "general.switch_layout"),
        switch,
        Setting::Switch,
        rtl,
        cx,
      )))
      .child(sep().child(self.setting_switch(
        "startup",
        tr(he, "general.startup"),
        startup,
        Setting::Startup,
        rtl,
        cx,
      )))
      .child(sep().child(self.setting_switch(
        "open-on-startup",
        tr(he, "general.open_on_startup"),
        open_on_startup,
        Setting::OpenSettingsOnStartup,
        rtl,
        cx,
      )))
      .child(
        sep()
          .child(self.setting_switch(
            "close-to-tray",
            tr(he, "general.close_to_tray"),
            close_to_tray,
            Setting::CloseToTray,
            rtl,
            cx,
          ))
          .child(
            div()
              .px_4()
              .pb_3()
              .text_sm()
              .text_color(theme::color(p.secondary))
              .child(paragraph(rtl, tr(he, "general.close_to_tray_hint"))),
          ),
      )
      .child(
        sep().child(
          self.setting_menu(
            "interface",
            tr(he, "general.interface_language"),
            Locale::from_code(&lang)
              .map(Locale::name)
              .unwrap_or(tr(he, "common.system")),
            languages,
            rtl,
            cx,
          ),
        ),
      )
      .child(sep().child(self.setting_menu(
        "appearance",
        tr(he, "general.appearance"),
        tr(he, appearance.label_key()),
        appearances,
        rtl,
        cx,
      )))
      .child(sep().child(self.setting_switch(
        "system-accent",
        tr(he, "general.system_accent"),
        system_accent,
        Setting::SystemAccent,
        rtl,
        cx,
      )))
  }
}
