//! Lo que sabe el estado central, contado para entender un problema: lo enseña Diagnóstico y lo lleva el
//! informe. Nada de lo que se escribe o se copia, ni direcciones públicas.

use super::super::trial::ROW as TRIAL;
use super::*;

impl Hub {
    pub(super) fn diagnostics(&self) -> Vec<(String, String)> {
        let mut lines = Lines::default();
        lines.add("Versión", &self.setup.version);
        lines.add("Windows", &self.setup.windows);
        lines.add("Equipo", &self.wake.model);
        lines.add("En marcha desde hace", describe(self.now - self.started));
        if let Some(development) = &self.setup.development {
            lines.add("Ajustes de desarrollo", development);
        }
        self.tell_network(&mut lines);
        self.tell_power(&mut lines);
        self.tell_agent(&mut lines);
        self.tell_trial(&mut lines);
        self.tell_viewer(&mut lines);
        self.tell_peers(&mut lines);
        let updates = self.updates.iter().flat_map(Updates::lines);
        updates.for_each(|(name, value)| lines.add(&name, value));
        lines.0
    }

    fn tell_network(&self, lines: &mut Lines) {
        let port = match self.port {
            None => "sin abrir".into(),
            Some(port) if self.setup.port != 0 && port != self.setup.port => {
                format!("UDP {port}; el habitual, {}, lo tiene otro programa", self.setup.port)
            }
            Some(port) => format!("UDP {port}"),
        };
        lines.add("Puerto", port);
        let mapping = match (self.settings.lan_only, self.port_open, self.port_problem) {
            (true, ..) => "solo se usa la red local",
            (_, None, _) => "comprobando",
            (_, Some(true), _) => "abierto",
            (_, Some(false), problem) => match problem.unwrap_or(PortProblem::Silent) {
                PortProblem::Silent => "cerrado: el router no contesta",
                PortProblem::Shared => "cerrado: el proveedor de internet comparte la dirección",
                PortProblem::Nested => "cerrado: hay otro router delante",
                PortProblem::Refused => "cerrado: el router no lo permite",
                PortProblem::Taken => "cerrado: los puertos del router están ocupados",
                PortProblem::Offline => "cerrado: el router no tiene internet",
            },
        };
        lines.add("Puerto en el router", mapping);
        let cloud = match (self.settings.cloud, self.cloud_refused) {
            _ if self.settings.lan_only => "solo se usa la red local",
            (CloudChoice::Own, _) if self.cloud_online => "conectado, a uno propio",
            _ if self.cloud_online => "conectado",
            (_, Some(CloudRefusal::Closed)) => "no admite más conexiones por ahora",
            (_, Some(CloudRefusal::Blocked)) => "no deja entrar a este PC",
            _ => "sin conexión",
        };
        lines.add("Punto de encuentro", cloud);
    }

    fn tell_power(&self, lines: &mut Lines) {
        let wake = &self.wake;
        if let Some(adapter) = &wake.adapter {
            lines.add(
                "Tarjeta de red",
                format!("{adapter}, {}", if wake.wired { "por cable" } else { "sin cable" }),
            );
            lines.add("Se despierta por la red", known(wake.armed));
            lines.add("Se enciende estando apagado", known(wake.from_shutdown));
        }
        lines.add("Inicio rápido de Windows", if wake.fast_startup_off { "desactivado" } else { "activado" });
        let sleeps = match wake.sleep.after_s {
            None => "no".into(),
            Some(seconds) => {
                let modern = if wake.sleep.modern { ", con suspensión moderna" } else { "" };
                format!("a los {} sin usarlo{modern}", describe(Duration::from_secs(seconds.into())))
            }
        };
        lines.add("Se duerme solo", sleeps);
        lines.add("Tiene batería", if wake.sleep.battery { "sí" } else { "no" });
        let stays = match (self.settings.keep_available, self.mains) {
            (false, _) => "no",
            (true, true) => "sí",
            (true, false) => "sí, pero no está enchufado",
        };
        lines.add("Mantenerlo disponible", stays);
    }

    fn tell_agent(&self, lines: &mut Lines) {
        let agent = &self.agent;
        lines.add("Agente", if agent.up { "listo" } else { "sin responder" });
        lines.add("Arranques del agente", agent.starts.to_string());
        let ability = &agent.ability;
        let shows = match (self.lasting_problem(0), self.dark) {
            (Some(why), _) => format!("no: {}", reason(why)),
            (None, Some(why)) => format!("la última vez no llegó la imagen: {}", reason(why)),
            (None, None) if agent.starts == 0 => "todavía no se sabe".into(),
            (None, None) => {
                let codecs: Vec<_> = ability.codecs.iter().map(|codec| codec_name(*codec)).collect();
                format!("sí, {} hasta {} cuadros por segundo", codecs.join(" y "), ability.max_fps)
            }
        };
        lines.add("Puede mostrar su pantalla", shows);
        lines.add("Tarjeta gráfica", &ability.gpu);
        lines.add("Controlador de video", &ability.driver);
        if let Some(step) = ability.using {
            let via = match step.via {
                Via::Nvenc => "directo de NVIDIA",
                Via::Vendor => "de la tarjeta a través de Windows",
                Via::Windows => "de Windows, en el procesador",
            };
            lines.add("Codificador en uso", format!("{}, {via}", codec_name(step.codec)));
        }
        lines.add("Codificadores descartados", names_of(&agent.avoided));
        for MonitorInfo { name, width, height, refresh_hz, .. } in &agent.monitors {
            lines.add(name, format!("{width}x{height} a {refresh_hz} Hz"));
        }
        lines.add("Pantalla segura a la vista", if agent.desktop.secure { "sí" } else { "no" });
        if let Some(text) = &agent.failure {
            lines.add("Último fallo del video", text);
        }
    }

    fn tell_trial(&self, lines: &mut Lines) {
        if self.trial.running {
            lines.add(TRIAL, "en marcha");
        } else {
            self.trial.lines.iter().for_each(|(name, value)| lines.add(name, value));
        }
    }

    fn tell_viewer(&self, lines: &mut Lines) {
        let Some(viewer) = &self.viewer else { return };
        let params = viewer.director.current();
        lines.add("Está mirando", self.name_of(viewer.peer));
        if let Some(info) = self.agent.info {
            let codec = codec_name(info.codec);
            lines.add("Video", format!("{codec} de {}x{} a {}", info.width, info.height, info.fps));
        }
        lines.add("Tasa pedida", mbps(params.bitrate_bps));
        if let Some(stats) = self.agent.stats {
            let EncoderStats { fps, bitrate_bps, encode_us_p50, encode_us_p95 } = stats;
            lines.add("Codificado", format!("{fps:.0} cuadros por segundo, {}", mbps(bitrate_bps)));
            lines.add("Codificar un cuadro", format!("{} (p95 {})", ms(encode_us_p50), ms(encode_us_p95)));
        }
    }

    fn tell_peers(&self, lines: &mut Lines) {
        for (id, peer) in &self.peers {
            let name = self.name_of(*id);
            let link = match (peer.link, peer.path) {
                (Link::Connecting, _) => "conectando",
                (Link::Interrupted, _) => "se cortó y está volviendo",
                (Link::Up, Some(PathKind::Local)) => "red local",
                (Link::Up, Some(PathKind::Direct)) => "directo",
                (Link::Up, Some(PathKind::Relay)) => "por relé",
                (Link::Down, _) | (Link::Up, None) => "sin conexión",
            };
            let version = peer.version.as_ref().map(|version| format!(", Slipcast {version}"));
            lines.add(&name, format!("{link}{}", version.unwrap_or_default()));
            if let Some(LinkStats { rtt_us, target_bps, loss_pct, .. }) = peer.stats {
                let rate = mbps(target_bps);
                let text = format!("{} ida y vuelta, {loss_pct:.1} % perdido, {rate}", ms(rtt_us));
                lines.add(&format!("{name}: red"), text);
            }
            if let Some(RxReport { decode_us, network_us, total_us, .. }) = peer.report {
                let (network, decode, total) = (ms(network_us), ms(decode_us), ms(total_us));
                let text = format!("red {network}, decodificar {decode}, total {total}");
                lines.add(&format!("{name}: imagen"), text);
            }
        }
    }

    /// Los nombres propios que pueden salir en los registros, y con qué cambiarlos en un informe.
    pub(super) fn known_names(&self) -> Vec<(String, String)> {
        let mut names = vec![(self.setup.name.clone(), "Este PC".to_owned())];
        let (mut phones, mut helpers) = (0, 0);
        for (id, peer) in &self.peers {
            let (kind, count) = match peer.record.kind {
                DeviceKind::Watcher => ("Ayudante", &mut helpers),
                _ => ("Celular", &mut phones),
            };
            *count += 1;
            let other = format!("{kind} {count}");
            // Al unirse, el registro lo cita como se le enseña a la persona.
            let shown = shown_name(&peer.record.name);
            let own = [Some(peer.record.name.clone()), Some(shown), self.names.get(id).cloned()];
            names.extend(own.into_iter().flatten().map(|name| (name, other.clone())));
        }
        names
    }
}

#[derive(Default)]
struct Lines(Vec<(String, String)>);

impl Lines {
    /// Lo que no se sabe no se pone.
    fn add(&mut self, name: &str, value: impl Into<String>) {
        let value = value.into();
        if !value.is_empty() {
            self.0.push((name.to_owned(), value));
        }
    }
}

fn codec_name(codec: Codec) -> &'static str {
    match codec {
        Codec::H264 => "H.264",
        Codec::Hevc => "HEVC",
    }
}

fn reason(why: NoPicture) -> &'static str {
    match why {
        NoPicture::NoScreen => "no hay ninguna pantalla encendida",
        NoPicture::NoEncoder => "ningún codificador funciona",
        NoPicture::MissingComponent => "a este Windows le falta la pieza que codifica video",
        NoPicture::OtherGpu => "la tarjeta gráfica de esa pantalla no deja capturarla",
        NoPicture::Broken => "una avería",
    }
}

fn known(answer: Answer) -> &'static str {
    match answer {
        Answer::Yes => "sí",
        Answer::No => "no",
        Answer::Unknown => "no se sabe",
    }
}

fn mbps(bps: u32) -> String {
    format!("{:.1} Mbps", f64::from(bps) / 1e6)
}

fn ms(us: u32) -> String {
    format!("{:.1} ms", f64::from(us) / 1000.0)
}

fn describe(time: Duration) -> String {
    let minutes = time.as_secs() / 60;
    match minutes {
        0 => format!("{} segundos", time.as_secs()),
        1..60 => format!("{minutes} minutos"),
        _ => format!("{} horas y {} minutos", minutes / 60, minutes % 60),
    }
}
