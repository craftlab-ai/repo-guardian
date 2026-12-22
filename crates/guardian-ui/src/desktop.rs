use notify_rust::Notification;
use tracing::warn;
use tray_icon::{
    menu::{Menu, MenuEvent, MenuId, MenuItem, PredefinedMenuItem},
    Icon, TrayIcon, TrayIconBuilder,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    ShowWindow,
    ToggleMode,
    TogglePause,
    PollNow,
    Quit,
}

/// Gerencia o ícone na bandeja do sistema (Windows/macOS/Linux) com menu nativo 100% Rust.
pub struct DesktopTray {
    _tray: TrayIcon,
    id_show: MenuId,
    id_mode: MenuId,
    id_pause: MenuId,
    id_poll: MenuId,
    id_quit: MenuId,
}

impl DesktopTray {
    pub fn try_new() -> Option<Self> {
        let menu = Menu::new();
        let item_show = MenuItem::new("Abrir RepoGuardian", true, None);
        let item_mode = MenuItem::new("Alternar Autônomo / Manual", true, None);
        let item_pause = MenuItem::new("Pausar / Retomar Daemon", true, None);
        let item_poll = MenuItem::new("Poll ETag Agora", true, None);
        let item_quit = MenuItem::new("Sair", true, None);

        let id_show = item_show.id().clone();
        let id_mode = item_mode.id().clone();
        let id_pause = item_pause.id().clone();
        let id_poll = item_poll.id().clone();
        let id_quit = item_quit.id().clone();

        let _ = menu.append(&item_show);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_mode);
        let _ = menu.append(&item_pause);
        let _ = menu.append(&item_poll);
        let _ = menu.append(&PredefinedMenuItem::separator());
        let _ = menu.append(&item_quit);

        let icon = build_shield_icon()?;
        match TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip("RepoGuardian · 100% Rust")
            .with_icon(icon)
            .build()
        {
            Ok(tray) => Some(Self {
                _tray: tray,
                id_show,
                id_mode,
                id_pause,
                id_poll,
                id_quit,
            }),
            Err(e) => {
                warn!(error = %e, "bandeja do sistema indisponível neste ambiente");
                None
            }
        }
    }

    pub fn poll_action(&self) -> Option<TrayAction> {
        let ev = MenuEvent::receiver().try_recv().ok()?;
        if ev.id == self.id_show {
            Some(TrayAction::ShowWindow)
        } else if ev.id == self.id_mode {
            Some(TrayAction::ToggleMode)
        } else if ev.id == self.id_pause {
            Some(TrayAction::TogglePause)
        } else if ev.id == self.id_poll {
            Some(TrayAction::PollNow)
        } else if ev.id == self.id_quit {
            Some(TrayAction::Quit)
        } else {
            None
        }
    }
}

/// Dispara notificação nativa do SO quando um checkpoint pré-merge entra em espera.
pub fn notify_checkpoint_pending(incident_id: &str, repo_name: &str, pr_number: Option<u64>) {
    let pr_tag = pr_number
        .map(|n| format!(" (PR #{n})"))
        .unwrap_or_default();
    let body = format!("{incident_id}{pr_tag} em {repo_name} aguarda aprovação antes do merge.");

    let _ = Notification::new()
        .summary("RepoGuardian · Checkpoint Pré-Merge")
        .body(&body)
        .show();
}

/// Gera em memória o ícone 32x32 minimalista (preto puro + borda branca + ponto âmbar central).
fn build_shield_icon() -> Option<Icon> {
    const SIZE: usize = 32;
    let mut rgba = vec![0u8; SIZE * SIZE * 4];

    for y in 0..SIZE {
        for x in 0..SIZE {
            let idx = (y * SIZE + x) * 4;
            let border = !(2..SIZE - 2).contains(&x) || !(2..SIZE - 2).contains(&y);
            let center_dot = (12..20).contains(&x) && (12..20).contains(&y);

            let (r, g, b, a) = if border {
                (242, 242, 242, 255) // branco cirúrgico
            } else if center_dot {
                (224, 159, 31, 255) // âmbar cirúrgico
            } else {
                (0, 0, 0, 255) // preto puro
            };

            rgba[idx] = r;
            rgba[idx + 1] = g;
            rgba[idx + 2] = b;
            rgba[idx + 3] = a;
        }
    }

    Icon::from_rgba(rgba, SIZE as u32, SIZE as u32).ok()
}
