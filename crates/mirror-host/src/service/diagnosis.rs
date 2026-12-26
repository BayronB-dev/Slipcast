//! Lo que sabe el estado central, contado para entender un problema: lo enseña Diagnóstico y lo lleva el
//! informe. Nada de lo que se escribe o se copia, ni direcciones públicas.

use super::*;
use crate::agent::video::trial;
use mirror_proto::language::both;

impl Hub {
    pub(super) fn diagnostics(&self, language: Language) -> Vec<(String, String)> {
        let mut lines = Lines { list: Vec::new(), language };
        lines.add(both("Versión", "Version"), &self.setup.version);
        lines.add(both("Windows", "Windows"), &self.setup.windows);
        lines.add(both("Equipo", "Computer"), &self.wake.model);
        lines.add(both("En marcha desde hace", "Running for"), describe(self.now - self.started, language));
        if let Some(development) = &self.setup.development {
            lines.add(both("Ajustes de desarrollo", "Development settings"), development);
        }
        self.tell_network(&mut lines);
        self.tell_power(&mut lines);
        self.tell_agent(&mut lines);
        self.tell_trial(&mut lines);
        self.tell_viewer(&mut lines);
        self.tell_peers(&mut lines);
        lines.list.extend(self.updates.iter().flat_map(|updates| updates.lines(language)));
        lines.list
    }

    fn tell_network(&self, lines: &mut Lines) {
        let language = lines.language;
        let port = match self.port {
            None => language.pick("sin abrir", "not open").into(),
            Some(port) if self.setup.port != 0 && port != self.setup.port => say!(
                language,
                "UDP {port}; el habitual, {}, lo tiene otro programa",
                "UDP {port}; another program is using the usual one, {}",
                self.setup.port
            ),
            Some(port) => format!("UDP {port}"),
        };
        lines.add(both("Puerto", "Port"), port);
        let lan_only = language.pick("solo se usa la red local", "only the local network is used");
        let mapping = match (self.settings.lan_only, self.port_open, self.port_problem) {
            (true, ..) => lan_only,
            (_, None, _) => language.pick("comprobando", "checking"),
            (_, Some(true), _) => language.pick("abierto", "open"),
            (_, Some(false), problem) => match problem.unwrap_or(PortProblem::Silent) {
                PortProblem::Silent => {
                    language.pick("cerrado: el router no contesta", "closed: the router isn't responding")
                }
                PortProblem::Shared => language.pick(
                    "cerrado: el proveedor de internet comparte la dirección",
                    "closed: your internet provider shares this address with other homes",
                ),
                PortProblem::Nested => language.pick(
                    "cerrado: hay otro router delante",
                    "closed: there's another router in front of it",
                ),
                PortProblem::Refused => {
                    language.pick("cerrado: el router no lo permite", "closed: the router doesn't allow it")
                }
                PortProblem::Taken => language.pick(
                    "cerrado: los puertos del router están ocupados",
                    "closed: the router's ports are already in use",
                ),
                PortProblem::Offline => language.pick(
                    "cerrado: el router no tiene internet",
                    "closed: the router has no internet connection",
                ),
            },
        };
        lines.add(both("Puerto en el router", "Port on the router"), mapping);
        let cloud = match (self.settings.cloud, self.cloud_refused) {
            _ if self.settings.lan_only => lan_only,
            (CloudChoice::Own, _) if self.cloud_online => {
                language.pick("conectado, a uno propio", "connected, to your own")
            }
            _ if self.cloud_online => language.pick("conectado", "connected"),
            (_, Some(CloudRefusal::Closed)) => language
                .pick("no admite más conexiones por ahora", "not accepting any more connections for now"),
            (_, Some(CloudRefusal::Blocked)) => {
                language.pick("no deja entrar a este PC", "not letting this PC in")
            }
            _ => language.pick("sin conexión", "not connected"),
        };
        lines.add(both("Punto de encuentro", "Meeting point"), cloud);
    }

    fn tell_power(&self, lines: &mut Lines) {
        let (language, wake) = (lines.language, &self.wake);
        if let Some(adapter) = &wake.adapter {
            let link = if wake.wired {
                language.pick("por cable", "wired")
            } else {
                language.pick("sin cable", "wireless")
            };
            lines.add(both("Tarjeta de red", "Network adapter"), format!("{adapter}, {link}"));
            lines.add(both("Se despierta por la red", "Wakes over the network"), known(wake.armed, language));
            lines.add(
                both("Se enciende estando apagado", "Can be turned on when shut down"),
                known(wake.from_shutdown, language),
            );
        }
        let fast_startup = if wake.fast_startup_off {
            language.pick("desactivado", "off")
        } else {
            language.pick("activado", "on")
        };
        lines.add(both("Inicio rápido de Windows", "Windows fast startup"), fast_startup);
        let sleeps = match wake.sleep.after_s {
            None => "no".into(),
            Some(seconds) => {
                let time = describe(Duration::from_secs(seconds.into()), language);
                let modern = if wake.sleep.modern {
                    language.pick(", con suspensión moderna", ", with Modern Standby")
                } else {
                    ""
                };
                say!(language, "tras {time} sin usarlo{modern}", "after {time} without use{modern}")
            }
        };
        lines.add(both("Se duerme solo", "Goes to sleep by itself"), sleeps);
        lines.add(both("Tiene batería", "Has a battery"), yes_or_no(wake.sleep.battery, language));
        let stays = match (self.settings.keep_available, self.mains) {
            (true, false) => language.pick("sí, pero no está enchufado", "yes, but it isn't plugged in"),
            (keep, _) => yes_or_no(keep, language),
        };
        lines.add(both("Mantenerlo disponible", "Keep this PC available"), stays);
    }

    fn tell_agent(&self, lines: &mut Lines) {
        let (language, agent) = (lines.language, &self.agent);
        let ready = if agent.up {
            language.pick("listo", "ready")
        } else {
            language.pick("sin responder", "not responding")
        };
        lines.add(both("Agente", "Agent"), ready);
        lines.add(both("Arranques del agente", "Times the agent started"), agent.starts.to_string());
        let ability = &agent.ability;
        let shows = match (self.lasting_problem(0), self.dark) {
            (Some(why), _) => format!("no: {}", reason(why, language)),
            (None, Some(why)) => {
                let why = reason(why, language);
                say!(
                    language,
                    "la última vez no llegó la imagen: {why}",
                    "last time, the picture didn't arrive: {why}"
                )
            }
            (None, None) if agent.starts == 0 => language.pick("todavía no se sabe", "not known yet").into(),
            (None, None) => {
                let codecs: Vec<_> = ability.codecs.iter().map(|codec| codec_name(*codec)).collect();
                let (codecs, fps) = (codecs.join(language.pick(" y ", " and ")), ability.max_fps);
                say!(
                    language,
                    "sí, {codecs} hasta {fps} cuadros por segundo",
                    "yes, {codecs} at up to {fps} frames per second"
                )
            }
        };
        lines.add(both("Puede mostrar su pantalla", "Can show its screen"), shows);
        lines.add(both("Tarjeta gráfica", "Graphics card"), &ability.gpu);
        lines.add(both("Controlador de video", "Video driver"), &ability.driver);
        if let Some(step) = ability.using {
            let via = match step.via {
                Via::Nvenc => language.pick("directo de NVIDIA", "straight from NVIDIA"),
                Via::Vendor => {
                    language.pick("de la tarjeta a través de Windows", "from the card through Windows")
                }
                Via::Windows => {
                    language.pick("de Windows, en el procesador", "from Windows, on the processor")
                }
            };
            lines.add(
                both("Codificador en uso", "Encoder in use"),
                format!("{}, {via}", codec_name(step.codec)),
            );
        }
        lines.add(both("Codificadores descartados", "Encoders ruled out"), names_of(&agent.avoided));
        for MonitorInfo { index, width, height, refresh_hz, .. } in &agent.monitors {
            let name = say!(language, "Pantalla {}", "Screen {}", index + 1);
            let shape =
                say!(language, "{width}x{height} a {refresh_hz} Hz", "{width}x{height} at {refresh_hz} Hz");
            lines.list.push((name, shape));
        }
        lines.add(
            both("Pantalla segura a la vista", "Secure screen showing"),
            yes_or_no(agent.desktop.secure, language),
        );
        if let Some(text) = &agent.failure {
            lines.add(both("Último fallo del video", "Last video failure"), text.text(language));
        }
    }

    fn tell_trial(&self, lines: &mut Lines) {
        let language = lines.language;
        if self.trial.running {
            lines.list.push((trial::name(language).into(), language.pick("en marcha", "running").into()));
        } else {
            lines.list.extend(trial::summary(&self.trial.notes, language));
        }
    }

    fn tell_viewer(&self, lines: &mut Lines) {
        let language = lines.language;
        let Some(viewer) = &self.viewer else { return };
        let params = viewer.director.current();
        lines.add(both("Está mirando", "Viewing now"), self.name_of(viewer.peer));
        if let Some(info) = self.agent.info {
            let StreamInfo { width, height, fps, .. } = info;
            let codec = codec_name(info.codec);
            lines.add(
                both("Video", "Video"),
                say!(language, "{codec} de {width}x{height} a {fps}", "{codec}, {width}x{height} at {fps}"),
            );
        }
        lines.add(both("Tasa pedida", "Requested bitrate"), mbps(params.bitrate_bps));
        if let Some(stats) = self.agent.stats {
            let EncoderStats { fps, bitrate_bps, encode_us_p50, encode_us_p95 } = stats;
            let rate = mbps(bitrate_bps);
            lines.add(
                both("Codificado", "Encoded"),
                say!(language, "{fps:.0} cuadros por segundo, {rate}", "{fps:.0} frames per second, {rate}"),
            );
            lines.add(
                both("Codificar un cuadro", "Encoding a frame"),
                format!("{} (p95 {})", ms(encode_us_p50), ms(encode_us_p95)),
            );
        }
    }

    fn tell_peers(&self, lines: &mut Lines) {
        let language = lines.language;
        for (id, peer) in &self.peers {
            let name = self.name_of(*id);
            let link = match (peer.link, peer.path) {
                (Link::Connecting, _) => language.pick("conectando", "connecting"),
                (Link::Interrupted, _) => {
                    language.pick("se cortó y está volviendo", "it dropped and is reconnecting")
                }
                (Link::Up, Some(PathKind::Local)) => language.pick("red local", "local network"),
                (Link::Up, Some(PathKind::Direct)) => language.pick("directo", "direct"),
                (Link::Up, Some(PathKind::Relay)) => language.pick("por relé", "through a relay"),
                (Link::Down, _) | (Link::Up, None) => language.pick("sin conexión", "not connected"),
            };
            let version = peer.version.as_ref().map(|version| format!(", Slipcast {version}"));
            lines.list.push((name.clone(), format!("{link}{}", version.unwrap_or_default())));
            if let Some(LinkStats { rtt_us, target_bps, loss_pct, .. }) = peer.stats {
                let (trip, rate) = (ms(rtt_us), mbps(target_bps));
                let text = say!(
                    language,
                    "{trip} ida y vuelta, {loss_pct:.1} % perdido, {rate}",
                    "{trip} round trip, {loss_pct:.1}% lost, {rate}"
                );
                lines.list.push((say!(language, "{name}: red", "{name}: network"), text));
            }
            if let Some(RxReport { decode_us, network_us, total_us, .. }) = peer.report {
                let (network, decode, total) = (ms(network_us), ms(decode_us), ms(total_us));
                let text = say!(
                    language,
                    "red {network}, decodificar {decode}, total {total}",
                    "network {network}, decoding {decode}, total {total}"
                );
                lines.list.push((say!(language, "{name}: imagen", "{name}: picture"), text));
            }
        }
    }

    /// Los nombres propios que pueden salir en los registros, y con qué cambiarlos en un informe.
    pub(super) fn known_names(&self, language: Language) -> Vec<(String, String)> {
        let mut names = vec![(self.setup.name.clone(), language.pick("Este PC", "This PC").to_owned())];
        let (mut phones, mut helpers) = (0, 0);
        for (id, peer) in &self.peers {
            let (kind, count) = match peer.record.kind {
                DeviceKind::Watcher => (language.pick("Ayudante", "Helper"), &mut helpers),
                _ => (language.pick("Celular", "Phone"), &mut phones),
            };
            *count += 1;
            let other = format!("{kind} {count}");
            // Al unirse, el registro lo cita como se le enseña a la persona.
            let shown = shown_name(&peer.record.name, language);
            let own = [Some(peer.record.name.clone()), Some(shown), self.names.get(id).cloned()];
            names.extend(own.into_iter().flatten().map(|name| (name, other.clone())));
        }
        names
    }
}

struct Lines {
    list: Vec<(String, String)>,
    language: Language,
}

impl Lines {
    /// Lo que no se sabe no se pone.
    fn add(&mut self, name: Both, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.list.push((name.text(self.language).to_owned(), value));
        }
    }
}

fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
    }
}

fn reason(why: NoPicture, language: Language) -> &'static str {
    match why {
        NoPicture::NoScreen => language.pick("no hay ninguna pantalla encendida", "no screen is turned on"),
        NoPicture::NoEncoder => language.pick("ningún codificador funciona", "no encoder works"),
        NoPicture::MissingComponent => language.pick(
            "a este Windows le falta la pieza que codifica video",
            "this Windows is missing the component that encodes video",
        ),
        NoPicture::OtherGpu => language.pick(
            "la tarjeta gráfica de esa pantalla no deja capturarla",
            "that screen's graphics card doesn't allow capturing it",
        ),
        NoPicture::Broken => language.pick("una avería", "something broke"),
    }
}

fn known(answer: Answer, language: Language) -> &'static str {
    match answer {
        Answer::Yes => yes_or_no(true, language),
        Answer::No => yes_or_no(false, language),
        Answer::Unknown => language.pick("no se sabe", "not known"),
    }
}

fn yes_or_no(yes: bool, language: Language) -> &'static str {
    if yes {
        language.pick("sí", "yes")
    } else {
        "no"
    }
}

fn mbps(bps: u32) -> String {
    format!("{:.1} Mbps", f64::from(bps) / 1e6)
}

fn ms(us: u32) -> String {
    format!("{:.1} ms", f64::from(us) / 1000.0)
}

fn describe(time: Duration, language: Language) -> String {
    let units = |count: u64, es, en| {
        let unit: &str = language.pick(es, en);
        format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
    };
    let minutes = time.as_secs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => units(time.as_secs(), "segundo", "second"),
        (0, minutes) => units(minutes, "minuto", "minute"),
        (hours, 0) => units(hours, "hora", "hour"),
        (hours, minutes) => {
            let (hours, minutes) = (units(hours, "hora", "hour"), units(minutes, "minuto", "minute"));
            say!(language, "{hours} y {minutes}", "{hours} and {minutes}")
        }
    }
}
