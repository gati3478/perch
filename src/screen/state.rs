//! What the screen holds, and what each message changes and asks for. No
//! I/O and no clock: time is only the instant handed in.

use crate::action::Action;
use crate::config::{GoTo, ScreenConfig};
use crate::glance::{Local, Net};
use crate::source::device::WifiState;
use crate::source::downloads::DownloadsState;
use crate::source::feeds::FeedsState;
use crate::source::seedbox::BoxState;
use crate::source::tunnel::TunnelState;
use std::time::{Duration, Instant};

/// How often the ages on the screen are drawn again with nothing else new.
const REDRAW_EVERY: Duration = Duration::from_secs(60);
/// A value older than this many of its intervals is drawn with its age.
const OLD_AFTER_INTERVALS: u32 = 2;
const REFRESHING: &str = "refreshing…";
const RESTARTING_THE_TUNNEL: &str = "restarting the tunnel…";
const RECONNECTING: &str = "reconnecting…";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    Key(Key),
    Resize,
    /// Once a second, with whether the panel is lit.
    Tick {
        lit: bool,
    },
    /// The power plan's name, at the start and when it changes.
    Plan(String),
    LocalRead(Local),
    NetRead(Net),
    ActionDone,
    /// TERM, HUP or INT, or the terminal gone.
    Signal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Refresh,
    Tunnel,
    Wifi,
    Quit,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    ReadLocal,
    ReadNet,
    Run(Action),
    /// The tab of the down service, for the terminal's window variable;
    /// none clears it.
    SetFault(Option<String>),
    Draw,
    Quit,
}

/// A value and when it arrived.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Read<T> {
    pub value: T,
    pub at: Instant,
}

/// The faults drawn on a line of their own, each with its key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Faults<'a> {
    pub tunnel: bool,
    pub wifi: bool,
    /// The first `go_to` entry's service among the down, with its tab.
    pub service: Option<&'a GoTo>,
}

#[derive(Debug)]
pub struct State {
    local_every: Duration,
    net_every: Duration,
    go_to: Vec<GoTo>,
    now: Instant,
    lit: bool,
    plan: Option<String>,
    local: Option<Read<Local>>,
    net: Option<Read<Net>>,
    local_running: bool,
    net_running: bool,
    /// A read asked for while one of its kind ran, started when it ends.
    local_again: bool,
    net_again: bool,
    refreshing: bool,
    action: Option<Action>,
    /// The window variable as last set.
    fault_tab: Option<String>,
    drawn_at: Instant,
    /// Which of this device's and the network's values were drawn old.
    drawn_old: (bool, bool),
}

impl State {
    /// The state at `now`, and what it asks for first.
    pub fn new(config: &ScreenConfig, now: Instant, lit: bool) -> (Self, Vec<Effect>) {
        let mut state = Self {
            local_every: Duration::from_secs(config.local_every_s),
            net_every: Duration::from_secs(config.net_every_s),
            go_to: config.go_to.clone(),
            now,
            lit,
            plan: None,
            local: None,
            net: None,
            local_running: false,
            net_running: false,
            local_again: false,
            net_again: false,
            refreshing: false,
            action: None,
            fault_tab: None,
            drawn_at: now,
            drawn_old: (false, false),
        };

        // A run killed outright may have left the variable set.
        let mut effects = vec![Effect::SetFault(None)];
        if lit {
            state.read_local(&mut effects, false);
            state.read_net(&mut effects, false);
        }
        state.draw_into(&mut effects);

        (state, effects)
    }

    pub fn update(&mut self, message: Message, now: Instant) -> Vec<Effect> {
        // Instants never go back; this keeps a late message from doing so.
        self.now = self.now.max(now);
        let mut effects = Vec::new();

        match message {
            Message::Key(Key::Quit) | Message::Signal => return vec![Effect::Quit],
            Message::Key(key) => self.key(key, &mut effects),
            Message::Resize => self.draw(&mut effects),
            Message::Tick { lit } => self.tick(lit, &mut effects),
            Message::Plan(plan) => {
                self.plan = Some(plan);
                self.draw(&mut effects);
            }
            Message::LocalRead(local) => {
                self.local = Some(Read {
                    value: local,
                    at: self.now,
                });
                self.local_running = false;
                if std::mem::take(&mut self.local_again) && self.lit {
                    self.read_local(&mut effects, false);
                }
                self.read_done(&mut effects);
            }
            Message::NetRead(net) => {
                self.net = Some(Read {
                    value: net,
                    at: self.now,
                });
                self.net_running = false;
                if std::mem::take(&mut self.net_again) && self.lit {
                    self.read_net(&mut effects, false);
                }
                self.set_fault(&mut effects);
                self.read_done(&mut effects);
            }
            Message::ActionDone => {
                if let Some(action) = self.action.take()
                    && self.lit
                {
                    // What the action changed is read at once.
                    self.refreshing = true;
                    self.read_local(&mut effects, true);
                    if action == Action::RestartTunnel {
                        self.read_net(&mut effects, true);
                    }
                }
                self.draw(&mut effects);
            }
        }

        effects
    }

    pub fn local(&self) -> Option<&Read<Local>> {
        self.local.as_ref()
    }

    pub fn plan(&self) -> Option<&str> {
        self.plan.as_deref()
    }

    pub fn net(&self) -> Option<&Read<Net>> {
        self.net.as_ref()
    }

    /// Seconds since the network was read.
    pub fn net_since_s(&self) -> u64 {
        self.net
            .as_ref()
            .map_or(0, |read| self.since(read.at).as_secs())
    }

    /// This device's values' age, once it is past twice their interval.
    pub fn local_old_s(&self) -> Option<u64> {
        self.old_s(self.local.as_ref().map(|read| read.at), self.local_every)
    }

    /// The network's values' age, once it is past twice their interval.
    pub fn net_old_s(&self) -> Option<u64> {
        self.old_s(self.net.as_ref().map(|read| read.at), self.net_every)
    }

    pub fn faults(&self) -> Faults<'_> {
        let local = self.local.as_ref().map(|read| &read.value);
        let down: &[String] = match self.net.as_ref().map(|read| &read.value.seedbox) {
            Some(BoxState::Down { names, .. }) => names,
            _ => &[],
        };

        Faults {
            tunnel: local.is_some_and(|local| {
                matches!(local.tunnel, TunnelState::Down | TunnelState::Retrying)
            }),
            wifi: local.is_some_and(|local| local.device.wifi == WifiState::Down),
            service: self
                .go_to
                .iter()
                .find(|go_to| down.contains(&go_to.service)),
        }
    }

    /// What the program is busy with, for the hint line.
    pub fn busy(&self) -> Option<&'static str> {
        match self.action {
            Some(Action::RestartTunnel) => Some(RESTARTING_THE_TUNNEL),
            Some(Action::ReconnectWifi) => Some(RECONNECTING),
            None => self.refreshing.then_some(REFRESHING),
        }
    }

    fn key(&mut self, key: Key, effects: &mut Vec<Effect>) {
        // A key during an action, or on a panel nobody sees, is dropped.
        if self.action.is_some() || !self.lit {
            return;
        }

        let faults = self.faults();
        let action = match key {
            Key::Refresh => {
                self.refreshing = true;
                self.read_local(effects, true);
                self.read_net(effects, true);
                self.draw(effects);
                return;
            }
            Key::Tunnel if faults.tunnel => Action::RestartTunnel,
            Key::Wifi if faults.wifi => Action::ReconnectWifi,
            Key::Tunnel | Key::Wifi | Key::Quit | Key::Other => return,
        };

        self.action = Some(action);
        effects.push(Effect::Run(action));
        self.draw(effects);
    }

    fn tick(&mut self, lit: bool, effects: &mut Vec<Effect>) {
        let woke = lit && !self.lit;
        self.lit = lit;
        if !lit {
            return;
        }

        if woke {
            self.read_local(effects, false);
            if self.fault_shows() || self.net_due(self.net_every) {
                self.read_net(effects, false);
            }
            self.draw(effects);
            return;
        }

        if self.local_due() {
            self.read_local(effects, false);
        }
        if self.net_due(self.net_every) {
            self.read_net(effects, false);
        }

        let old = (self.local_old_s().is_some(), self.net_old_s().is_some());
        if self.since(self.drawn_at) >= REDRAW_EVERY || old != self.drawn_old {
            self.draw(effects);
        }
    }

    fn local_due(&self) -> bool {
        self.local
            .as_ref()
            .is_none_or(|read| self.since(read.at) >= self.local_every)
    }

    /// Due past `every`, or past the local interval while a fault shows.
    fn net_due(&self, every: Duration) -> bool {
        let every = if self.fault_shows() {
            self.local_every
        } else {
            every
        };

        self.net
            .as_ref()
            .is_none_or(|read| self.since(read.at) >= every)
    }

    /// Whether the box's line or the downloads' shows anything but well, or
    /// Wi-Fi is down.
    fn fault_shows(&self) -> bool {
        let local = self.local.as_ref().is_some_and(|read| {
            read.value.tunnel != TunnelState::Ok || read.value.device.wifi == WifiState::Down
        });
        let net = self.net.as_ref().is_some_and(|read| {
            !matches!(read.value.seedbox, BoxState::Up { .. })
                || !matches!(read.value.downloads, DownloadsState::Counts { .. })
                || !matches!(read.value.feeds, FeedsState::Unread(_))
        });

        local || net
    }

    /// Starts a read of this device, or, when one runs and `again`, asks
    /// for another when it ends: the running one may have begun before
    /// what it is asked for.
    fn read_local(&mut self, effects: &mut Vec<Effect>, again: bool) {
        if self.local_running {
            self.local_again |= again;
        } else {
            self.local_running = true;
            effects.push(Effect::ReadLocal);
        }
    }

    fn read_net(&mut self, effects: &mut Vec<Effect>, again: bool) {
        if self.net_running {
            self.net_again |= again;
        } else {
            self.net_running = true;
            effects.push(Effect::ReadNet);
        }
    }

    fn read_done(&mut self, effects: &mut Vec<Effect>) {
        if !self.local_running && !self.net_running {
            self.refreshing = false;
        }
        self.draw(effects);
    }

    fn set_fault(&mut self, effects: &mut Vec<Effect>) {
        let tab = self.faults().service.map(|go_to| go_to.tab.clone());

        if tab != self.fault_tab {
            self.fault_tab.clone_from(&tab);
            effects.push(Effect::SetFault(tab));
        }
    }

    /// A draw, unless the panel is off: nobody would see it.
    fn draw(&mut self, effects: &mut Vec<Effect>) {
        if self.lit {
            self.draw_into(effects);
        }
    }

    fn draw_into(&mut self, effects: &mut Vec<Effect>) {
        self.drawn_at = self.now;
        self.drawn_old = (self.local_old_s().is_some(), self.net_old_s().is_some());
        effects.push(Effect::Draw);
    }

    fn since(&self, at: Instant) -> Duration {
        self.now.saturating_duration_since(at)
    }

    fn old_s(&self, at: Option<Instant>, every: Duration) -> Option<u64> {
        let age = self.since(at?);

        (age > every * OLD_AFTER_INTERVALS).then_some(age.as_secs())
    }
}

#[cfg(test)]
mod tests {
    use super::{Effect, Key, Message, State};
    use crate::action::Action;
    use crate::config::{GoTo, ScreenConfig, fake_config};
    use crate::glance::{Local, Net};
    use crate::source::device::{BatteryState, DeviceState, TailnetState, WifiState};
    use crate::source::downloads::DownloadsState;
    use crate::source::feeds::FeedsState;
    use crate::source::reach::Reach;
    use crate::source::seedbox::{BoxState, Report};
    use crate::source::tunnel::TunnelState;
    use std::time::{Duration, Instant};

    fn config() -> ScreenConfig {
        let mut screen = fake_config().screen;
        screen.go_to = vec![
            go_to("radarr", "ops"),
            go_to("screen:proxy", "agents"),
            go_to("qbittorrent", "torrent"),
        ];
        screen
    }

    fn go_to(service: &str, tab: &str) -> GoTo {
        GoTo {
            service: service.to_owned(),
            tab: tab.to_owned(),
        }
    }

    fn local() -> Local {
        Local {
            tunnel: TunnelState::Ok,
            device: DeviceState {
                battery: BatteryState::Unknown,
                wifi: WifiState::Signal(48),
                tailnet: TailnetState::Up,
            },
        }
    }

    fn report() -> Report {
        Report {
            checked_s: 60,
            recent: Vec::new(),
        }
    }

    fn net() -> Net {
        Net {
            seedbox: BoxState::Up {
                count: 8,
                report: report(),
            },
            downloads: DownloadsState::Counts {
                active: 0,
                arrived_today: 0,
            },
            feeds: FeedsState::Unread(3),
            reach: vec![('m', Reach::Up)],
        }
    }

    fn down(names: &[&str]) -> Net {
        Net {
            seedbox: BoxState::Down {
                names: names.iter().map(|name| (*name).to_owned()).collect(),
                report: report(),
            },
            ..net()
        }
    }

    fn tunnel(state: TunnelState) -> Local {
        Local {
            tunnel: state,
            ..local()
        }
    }

    fn wifi_down() -> Local {
        Local {
            device: DeviceState {
                wifi: WifiState::Down,
                ..local().device
            },
            ..local()
        }
    }

    /// A screen at t0 with the panel lit and both first reads back.
    struct Screen {
        state: State,
        t0: Instant,
    }

    impl Screen {
        fn started() -> Self {
            Self::started_with(local(), net())
        }

        fn started_with(local: Local, net: Net) -> Self {
            let t0 = Instant::now();
            let (mut state, _) = State::new(&config(), t0, true);
            state.update(Message::LocalRead(local), t0);
            state.update(Message::NetRead(net), t0);

            Self { state, t0 }
        }

        fn at(&mut self, seconds: u64, message: Message) -> Vec<Effect> {
            self.state
                .update(message, self.t0 + Duration::from_secs(seconds))
        }

        fn tick(&mut self, seconds: u64) -> Vec<Effect> {
            self.at(seconds, Message::Tick { lit: true })
        }

        fn key(&mut self, seconds: u64, key: Key) -> Vec<Effect> {
            self.at(seconds, Message::Key(key))
        }
    }

    fn reads(effects: &[Effect]) -> Vec<&Effect> {
        effects
            .iter()
            .filter(|effect| matches!(effect, Effect::ReadLocal | Effect::ReadNet))
            .collect()
    }

    #[test]
    fn the_start_reads_both_clears_the_fault_variable_and_draws() {
        let (_, effects) = State::new(&config(), Instant::now(), true);

        assert_eq!(
            effects,
            [
                Effect::SetFault(None),
                Effect::ReadLocal,
                Effect::ReadNet,
                Effect::Draw
            ]
        );
    }

    #[test]
    fn a_start_with_the_panel_off_reads_nothing() {
        let (_, effects) = State::new(&config(), Instant::now(), false);

        assert_eq!(reads(&effects), [] as [&Effect; 0]);
    }

    #[test]
    fn a_new_plan_is_drawn_at_once_and_reads_nothing() {
        let mut screen = Screen::started();

        let effects = screen.at(1, Message::Plan("long haul".to_owned()));

        assert_eq!(effects, [Effect::Draw]);
        assert_eq!(screen.state.plan(), Some("long haul"));
    }

    #[test]
    fn a_plan_changed_with_the_panel_off_is_drawn_when_it_is_on() {
        let mut screen = Screen::started();
        screen.at(1, Message::Tick { lit: false });

        assert_eq!(screen.at(2, Message::Plan("long haul".to_owned())), []);
        assert!(screen.tick(3).contains(&Effect::Draw));
        assert_eq!(screen.state.plan(), Some("long haul"));
    }

    #[test]
    fn this_device_is_read_every_local_interval() {
        let mut screen = Screen::started();

        assert_eq!(reads(&screen.tick(29)), [] as [&Effect; 0]);
        assert_eq!(reads(&screen.tick(30)), [&Effect::ReadLocal]);
    }

    #[test]
    fn the_network_is_read_every_net_interval_when_all_is_well() {
        let mut screen = Screen::started();
        screen.tick(30);
        screen.at(31, Message::LocalRead(local()));

        assert!(!screen.tick(299).contains(&Effect::ReadNet));
        assert!(screen.tick(300).contains(&Effect::ReadNet));
    }

    #[test]
    fn both_are_read_every_local_interval_while_a_fault_shows() {
        let faults = [
            (local(), down(&["plex"])),
            (tunnel(TunnelState::Retrying), net()),
            (tunnel(TunnelState::Starting), net()),
            (
                local(),
                Net {
                    downloads: DownloadsState::NoAnswer,
                    ..net()
                },
            ),
            (
                local(),
                Net {
                    feeds: FeedsState::Unknown,
                    ..net()
                },
            ),
            (
                local(),
                Net {
                    seedbox: BoxState::CannotTell("unreachable".to_owned()),
                    ..net()
                },
            ),
        ];

        for (local, net) in faults {
            let mut screen = Screen::started_with(local.clone(), net.clone());

            assert_eq!(
                reads(&screen.tick(30)),
                [&Effect::ReadLocal, &Effect::ReadNet],
                "{local:?} {net:?}"
            );
        }
    }

    #[test]
    fn wifi_down_alone_reads_the_network_every_local_interval() {
        let mut screen = Screen::started_with(wifi_down(), net());

        assert_eq!(
            reads(&screen.tick(30)),
            [&Effect::ReadLocal, &Effect::ReadNet]
        );
    }

    #[test]
    fn r_reads_both_and_says_refreshing_until_both_are_back() {
        let mut screen = Screen::started();

        let effects = screen.key(5, Key::Refresh);
        assert_eq!(reads(&effects), [&Effect::ReadLocal, &Effect::ReadNet]);
        assert!(effects.contains(&Effect::Draw));
        assert_eq!(screen.state.busy(), Some("refreshing…"));

        screen.at(6, Message::LocalRead(local()));
        assert_eq!(screen.state.busy(), Some("refreshing…"));

        let effects = screen.at(7, Message::NetRead(net()));
        assert_eq!(screen.state.busy(), None);
        assert!(effects.contains(&Effect::Draw));
    }

    #[test]
    fn r_during_a_read_asks_for_another_when_it_ends() {
        let mut screen = Screen::started();
        assert!(screen.tick(300).contains(&Effect::ReadNet));
        screen.at(300, Message::LocalRead(local()));

        assert_eq!(reads(&screen.key(301, Key::Refresh)), [&Effect::ReadLocal]);
        assert_eq!(screen.state.busy(), Some("refreshing…"));

        let effects = screen.at(302, Message::NetRead(net()));
        assert_eq!(reads(&effects), [&Effect::ReadNet]);
        screen.at(302, Message::LocalRead(local()));
        assert_eq!(screen.state.busy(), Some("refreshing…"));

        screen.at(303, Message::NetRead(net()));
        assert_eq!(screen.state.busy(), None);
    }

    #[test]
    fn nothing_is_read_or_drawn_while_the_panel_is_off() {
        let mut screen = Screen::started();

        for second in 1..=900 {
            let effects = screen.at(second, Message::Tick { lit: false });
            assert_eq!(effects, [], "at {second} s");
        }
        assert_eq!(screen.key(901, Key::Refresh), []);
    }

    #[test]
    fn a_read_asked_for_again_is_not_started_once_the_panel_is_off() {
        let mut screen = Screen::started();
        screen.tick(300);
        screen.key(301, Key::Refresh);
        screen.at(302, Message::Tick { lit: false });

        assert_eq!(screen.at(303, Message::LocalRead(local())), []);
        assert_eq!(screen.at(303, Message::NetRead(net())), []);
    }

    #[test]
    fn the_panel_coming_on_reads_this_device_at_once_and_the_network_only_if_due() {
        let mut screen = Screen::started();
        screen.at(10, Message::Tick { lit: false });

        let effects = screen.tick(100);
        assert_eq!(reads(&effects), [&Effect::ReadLocal]);
        assert!(effects.contains(&Effect::Draw));

        let mut screen = Screen::started();
        screen.at(10, Message::Tick { lit: false });

        assert_eq!(
            reads(&screen.tick(301)),
            [&Effect::ReadLocal, &Effect::ReadNet]
        );
    }

    #[test]
    fn the_panel_coming_on_reads_the_network_at_once_while_a_fault_shows() {
        let mut screen = Screen::started_with(local(), down(&["plex"]));
        screen.at(10, Message::Tick { lit: false });

        assert_eq!(
            reads(&screen.tick(12)),
            [&Effect::ReadLocal, &Effect::ReadNet]
        );
    }

    #[test]
    fn no_second_read_of_a_kind_starts_while_one_runs() {
        let mut screen = Screen::started();
        assert_eq!(
            reads(&screen.tick(300)),
            [&Effect::ReadLocal, &Effect::ReadNet]
        );

        screen.at(301, Message::Tick { lit: false });
        assert_eq!(reads(&screen.tick(302)), [] as [&Effect; 0]);
        for second in 303..=400 {
            assert_eq!(reads(&screen.tick(second)), [] as [&Effect; 0], "{second}");
        }

        screen.at(401, Message::LocalRead(local()));
        screen.at(401, Message::NetRead(net()));
        assert_eq!(reads(&screen.tick(431)), [&Effect::ReadLocal]);
    }

    #[test]
    fn t_restarts_the_tunnel_only_while_its_fault_line_is_drawn() {
        let mut screen = Screen::started();
        assert_eq!(screen.key(1, Key::Tunnel), []);

        for state in [TunnelState::Down, TunnelState::Retrying] {
            let mut screen = Screen::started_with(tunnel(state), net());
            let effects = screen.key(1, Key::Tunnel);

            assert_eq!(effects, [Effect::Run(Action::RestartTunnel), Effect::Draw]);
            assert_eq!(screen.state.busy(), Some("restarting the tunnel…"));
        }

        for state in [TunnelState::Starting, TunnelState::Unknown] {
            let mut screen = Screen::started_with(tunnel(state), net());

            assert_eq!(screen.key(1, Key::Tunnel), [], "{state:?}");
        }
    }

    #[test]
    fn w_reconnects_only_while_its_fault_line_is_drawn() {
        let mut screen = Screen::started();
        assert_eq!(screen.key(1, Key::Wifi), []);

        let mut screen = Screen::started_with(wifi_down(), net());
        assert_eq!(
            screen.key(1, Key::Wifi),
            [Effect::Run(Action::ReconnectWifi), Effect::Draw]
        );
        assert_eq!(screen.state.busy(), Some("reconnecting…"));
    }

    #[test]
    fn a_key_during_an_action_is_dropped_and_the_action_stays_named() {
        let mut screen = Screen::started_with(tunnel(TunnelState::Down), net());
        screen.key(1, Key::Tunnel);

        for key in [Key::Refresh, Key::Tunnel, Key::Wifi, Key::Other] {
            assert_eq!(screen.key(2, key), [], "{key:?}");
            assert_eq!(screen.state.busy(), Some("restarting the tunnel…"));
        }
    }

    #[test]
    fn a_finished_tunnel_restart_reads_both() {
        let mut screen = Screen::started_with(tunnel(TunnelState::Down), net());
        screen.key(1, Key::Tunnel);
        let effects = screen.at(7, Message::ActionDone);

        assert_eq!(reads(&effects), [&Effect::ReadLocal, &Effect::ReadNet]);
        assert!(effects.contains(&Effect::Draw));
        assert_eq!(screen.state.busy(), Some("refreshing…"));
    }

    #[test]
    fn a_finished_reconnect_reads_this_device() {
        let mut screen = Screen::started_with(wifi_down(), net());
        screen.key(1, Key::Wifi);
        let effects = screen.at(9, Message::ActionDone);

        assert_eq!(reads(&effects), [&Effect::ReadLocal]);
        assert_eq!(screen.state.busy(), Some("refreshing…"));
    }

    #[test]
    fn an_unknown_key_changes_nothing_and_delays_nothing() {
        let mut screen = Screen::started();

        assert_eq!(screen.key(29, Key::Other), []);
        assert_eq!(reads(&screen.tick(30)), [&Effect::ReadLocal]);
    }

    #[test]
    fn the_fault_variable_names_the_first_go_to_service_down() {
        let mut screen = Screen::started();

        let effects = screen.at(1, Message::NetRead(down(&["qbittorrent", "radarr"])));
        assert!(
            effects.contains(&Effect::SetFault(Some("ops".to_owned()))),
            "{effects:?}"
        );
        assert_eq!(
            screen
                .state
                .faults()
                .service
                .map(|go_to| go_to.service.as_str()),
            Some("radarr")
        );

        let effects = screen.at(2, Message::NetRead(down(&["qbittorrent", "radarr"])));
        assert!(
            !effects
                .iter()
                .any(|effect| matches!(effect, Effect::SetFault(_))),
            "unchanged, not set again: {effects:?}"
        );

        let effects = screen.at(3, Message::NetRead(down(&["plex", "screen:proxy"])));
        assert!(effects.contains(&Effect::SetFault(Some("agents".to_owned()))));

        let effects = screen.at(4, Message::NetRead(down(&["plex"])));
        assert!(effects.contains(&Effect::SetFault(None)), "{effects:?}");
        assert_eq!(screen.state.faults().service, None);

        screen.at(5, Message::NetRead(down(&["screen:proxy"])));
        let effects = screen.at(6, Message::NetRead(net()));
        assert!(effects.contains(&Effect::SetFault(None)), "{effects:?}");
    }

    #[test]
    fn a_service_name_must_match_whole() {
        let screen = Screen::started_with(local(), down(&["screen", "proxy", "radarr2"]));

        assert_eq!(screen.state.faults().service, None);
    }

    #[test]
    fn ctrl_c_and_a_signal_quit_even_during_an_action() {
        let mut screen = Screen::started_with(tunnel(TunnelState::Down), net());
        assert_eq!(screen.key(1, Key::Quit), [Effect::Quit]);
        assert_eq!(screen.at(1, Message::Signal), [Effect::Quit]);

        screen.key(2, Key::Tunnel);
        assert_eq!(screen.key(3, Key::Quit), [Effect::Quit]);
        assert_eq!(screen.at(3, Message::Signal), [Effect::Quit]);
    }

    #[test]
    fn a_value_is_old_past_twice_its_interval() {
        let mut screen = Screen::started();
        screen.at(10, Message::Tick { lit: false });

        screen.at(60, Message::Tick { lit: false });
        assert_eq!(screen.state.local_old_s(), None);
        screen.at(61, Message::Tick { lit: false });
        assert_eq!(screen.state.local_old_s(), Some(61));

        screen.at(600, Message::Tick { lit: false });
        assert_eq!(screen.state.net_old_s(), None);
        screen.at(601, Message::Tick { lit: false });
        assert_eq!(screen.state.net_old_s(), Some(601));
        assert_eq!(screen.state.net_since_s(), 601);
    }

    #[test]
    fn a_tick_with_nothing_new_draws_nothing_until_a_minute_has_passed() {
        let mut config = config();
        config.local_every_s = 3600;
        config.net_every_s = 3600;
        let t0 = Instant::now();
        let (state, _) = State::new(&config, t0, true);
        let mut screen = Screen { state, t0 };
        screen.at(0, Message::NetRead(net()));
        screen.at(1, Message::LocalRead(local()));

        for second in 2..=60 {
            assert_eq!(screen.tick(second), [], "at {second} s");
        }
        assert_eq!(screen.tick(61), [Effect::Draw]);
        assert_eq!(screen.tick(62), []);
    }

    #[test]
    fn a_value_turning_old_is_drawn_at_once() {
        let mut screen = Screen::started();
        screen.at(1, Message::Key(Key::Refresh));
        screen.at(59, Message::Resize);

        // The reads r asked for never come back: at 62 s this device's
        // values are past twice 30 s.
        assert!(!screen.tick(60).contains(&Effect::Draw));
        assert!(screen.tick(62).contains(&Effect::Draw));
    }

    #[test]
    fn a_resize_draws() {
        let mut screen = Screen::started();

        assert_eq!(screen.at(3, Message::Resize), [Effect::Draw]);
    }

    #[test]
    fn a_read_back_is_drawn() {
        let mut screen = Screen::started();
        screen.tick(30);

        assert!(
            screen
                .at(31, Message::LocalRead(local()))
                .contains(&Effect::Draw)
        );
    }

    #[test]
    fn a_read_that_lands_while_the_panel_is_off_is_kept_and_not_drawn() {
        let mut screen = Screen::started();
        screen.tick(30);
        screen.at(31, Message::Tick { lit: false });

        assert_eq!(screen.at(32, Message::LocalRead(wifi_down())), []);
        assert!(screen.state.faults().wifi);
    }

    #[test]
    fn a_fault_line_for_each_fault() {
        let screen = Screen::started_with(tunnel(TunnelState::Down), down(&["qbittorrent"]));
        let faults = screen.state.faults();

        assert!(faults.tunnel);
        assert!(!faults.wifi);
        assert_eq!(
            faults.service.map(|go_to| go_to.tab.as_str()),
            Some("torrent")
        );

        let screen = Screen::started_with(wifi_down(), net());
        assert!(screen.state.faults().wifi);
    }

    #[test]
    fn a_clock_that_goes_back_is_no_age() {
        let mut screen = Screen::started();
        screen.at(100, Message::Tick { lit: true });
        screen.state.update(Message::Tick { lit: true }, screen.t0);

        assert_eq!(screen.state.local_old_s(), Some(100));
    }
}
