//! `ackee package --server --target linux` (Phase 88b): a dedicated server for Linux hosts and
//! containers, in a directory of its own.
//!
//! ```text
//! dist/<game>_server_linux/
//!   <game>_server            the dedicated server, built for x86_64-unknown-linux-gnu
//!   lib<game>.so             the gameplay module, built for Linux (none for a graph game)
//!   <game>.ackpak            the cooked assets
//!   graphs/<name>/           each graph module's graphs, if the project has any
//!   server.toml              how the server starts: the [net] port on every interface, and
//!                            the status endpoint on the next port
//!   Dockerfile               a container image of this directory (debian:bookworm-slim)
//!   .dockerignore
//!   <game>-server.service    a systemd unit for a host with the directory in /opt
//!   agones/fleet.yaml        an Agones fleet of the image, reporting through its sidecar
//!   README-server.txt        how to run each of them
//!   THIRD-PARTY-NOTICES.txt
//! ```
//!
//! Nothing here builds for Linux on Windows: Windows has no Linux linker. The server and the
//! module come built: `--server-exe` (or `ACKEE_SERVER_LINUX`) names the server, and
//! `--server-module` a Rust or C++ game's module, both made on Linux or in WSL with
//! `cargo build --release -p ackee_server` and the project's own build. On Linux the
//! `ackee_server` beside `ackee` and a release build of the module are used when they are not
//! named. A graph game has no module, so it packages from any machine.

use std::path::{Path, PathBuf};

use ackee_project::game_file::{GameFileServer, SERVER_FILE};
use ackee_project::{Language, Project};

use crate::package::{self, GameParts};

/// The Linux target the server is built for.
pub const LINUX_TARGET: &str = "x86_64-unknown-linux-gnu";

/// What a Linux server package holds.
#[derive(Debug)]
pub struct LinuxServer {
    pub dir: PathBuf,
    pub executable: PathBuf,
    pub module: Option<PathBuf>,
    pub pack: PathBuf,
    pub dockerfile: PathBuf,
    pub unit: PathBuf,
    pub fleet: PathBuf,
    /// Whether the server links the ALSA library, which the image then installs.
    pub needs_alsa: bool,
}

/// Where the built pieces come from.
#[derive(Debug, Clone, Default)]
pub struct LinuxInputs {
    /// The Linux `ackee_server`.
    pub server: Option<PathBuf>,
    /// The game's module built for Linux.
    pub module: Option<PathBuf>,
    pub build_id: Option<String>,
}

/// The default output directory.
pub fn default_out(project: &Project) -> PathBuf {
    package::default_dist(project).join(format!("{}_server_linux", project.manifest.project.name))
}

/// Whether `binary` is an x86-64 Linux executable or library (an ELF file for that machine).
pub fn is_linux_x86_64(binary: &[u8]) -> bool {
    // ELF magic, 64-bit, little-endian, and e_machine 62 (x86-64) at offset 18.
    binary.len() > 20
        && &binary[..4] == b"\x7fELF"
        && binary[4] == 2
        && binary[5] == 1
        && u16::from_le_bytes([binary[18], binary[19]]) == 62
}

/// Whether a Linux binary asks for the ALSA library at load time.
pub fn links_alsa(binary: &[u8]) -> bool {
    binary
        .windows(b"libasound.so".len())
        .any(|w| w == b"libasound.so")
}

fn read_binary(path: &Path, what: &str) -> Result<Vec<u8>, String> {
    let bytes = std::fs::read(path)
        .map_err(|e| format!("cannot read the {what} `{}`: {e}", path.display()))?;
    if !is_linux_x86_64(&bytes) {
        return Err(format!(
            "the {what} `{}` is not an x86-64 Linux binary; build it on Linux or in WSL for {LINUX_TARGET}",
            path.display()
        ));
    }
    Ok(bytes)
}

/// Finds the Linux server: as given, `ACKEE_SERVER_LINUX`, or on Linux the one beside `ackee`.
fn linux_server(inputs: &LinuxInputs) -> Result<PathBuf, String> {
    if let Some(path) = inputs
        .server
        .clone()
        .or_else(|| std::env::var_os("ACKEE_SERVER_LINUX").map(PathBuf::from))
    {
        return Ok(path);
    }
    if cfg!(target_os = "linux") {
        return crate::paths::server_executable();
    }
    Err(format!(
        "a Linux server package needs the Linux `ackee_server`: build it on Linux or in WSL with \
         `cargo build --release -p ackee_server` (target {LINUX_TARGET}) and pass it with \
         --server-exe, or set ACKEE_SERVER_LINUX"
    ))
}

/// Finds the game's Linux module: as given, or on Linux a release build of the project.
fn linux_module(project: &Project, inputs: &LinuxInputs) -> Result<Option<PathBuf>, String> {
    if project.manifest.project.language == Language::Graph {
        if inputs.module.is_some() {
            return Err("a graph game has no module; leave out --server-module".into());
        }
        return Ok(None);
    }
    if let Some(module) = &inputs.module {
        return Ok(Some(module.clone()));
    }
    if cfg!(target_os = "linux") {
        return crate::builder::build_profile(project, crate::builder::Profile::Release);
    }
    Err(format!(
        "a {} game's Linux server needs its module built for Linux: build the project on Linux \
         or in WSL (release) and pass the .so with --server-module",
        project.manifest.project.language.display_name()
    ))
}

/// Packages `project`'s dedicated server for Linux in `out`.
pub fn package_linux_server(
    project: &Project,
    out: &Path,
    inputs: &LinuxInputs,
) -> Result<LinuxServer, String> {
    let server = linux_server(inputs)?;
    let server_bytes = read_binary(&server, "server")?;
    let module = linux_module(project, inputs)?;
    if let Some(module) = &module {
        read_binary(module, "module")?;
    }
    let name = project.manifest.project.name.clone();

    let (pack, scene, input) = package::prepare_and_cook(project, out)?;
    let executable = out.join(format!("{name}_server"));
    std::fs::write(&executable, &server_bytes)
        .map_err(|e| format!("cannot write `{}`: {e}", executable.display()))?;
    set_executable(&executable)?;
    let mut modules = Vec::new();
    let module_out = match &module {
        Some(module) => {
            let file = module
                .file_name()
                .ok_or("the module path has no file name")?
                .to_string_lossy()
                .into_owned();
            let to = out.join(&file);
            std::fs::copy(module, &to)
                .map_err(|e| format!("cannot copy `{}`: {e}", module.display()))?;
            modules.push(file);
            Some(to)
        }
        None => None,
    };
    let graphs = package::copy_graph_modules(project, out)?;
    package::write_notices(out)?;

    let port = project.manifest.net.port;
    let status_port = port
        .checked_add(1)
        .ok_or("[net] port leaves no room for the status port")?;
    let mut config = package::game_file(
        project,
        GameParts {
            modules,
            linked: Vec::new(),
            graphs,
            packs: Vec::new(),
            scene,
            input,
            // A server has no window.
            splash: None,
            build_id: inputs.build_id.clone(),
        },
    );
    config.server = Some(GameFileServer {
        listen: format!("0.0.0.0:{port}"),
        status: Some(format!("0.0.0.0:{status_port}")),
        fleet: None,
    });
    let config_path = out.join(SERVER_FILE);
    write(&config_path, &config.to_toml())?;

    let needs_alsa = links_alsa(&server_bytes);
    let files = ServerFiles {
        name: &name,
        port,
        status_port,
        build: inputs.build_id.as_deref().unwrap_or("latest"),
        needs_alsa,
    };
    let dockerfile = out.join("Dockerfile");
    write(&dockerfile, &files.dockerfile())?;
    write(&out.join(".dockerignore"), "saves/\nlogs/\ncrashes/\n")?;
    let unit = out.join(format!("{name}-server.service"));
    write(&unit, &files.systemd_unit())?;
    let fleet_dir = out.join("agones");
    std::fs::create_dir_all(&fleet_dir)
        .map_err(|e| format!("cannot create `{}`: {e}", fleet_dir.display()))?;
    let fleet = fleet_dir.join("fleet.yaml");
    write(&fleet, &files.agones_fleet())?;
    write(&out.join("README-server.txt"), &files.readme())?;
    Ok(LinuxServer {
        dir: out.to_owned(),
        executable,
        module: module_out,
        pack,
        dockerfile,
        unit,
        fleet,
        needs_alsa,
    })
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("cannot write `{}`: {e}", path.display()))
}

#[cfg(unix)]
fn set_executable(path: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .map_err(|e| format!("cannot make `{}` executable: {e}", path.display()))
}

/// On Windows the bit is set where it counts: the Dockerfile copies the server with `--chmod`.
#[cfg(not(unix))]
fn set_executable(_: &Path) -> Result<(), String> {
    Ok(())
}

/// The text files a Linux server package carries.
#[derive(Debug, Clone)]
pub struct ServerFiles<'a> {
    pub name: &'a str,
    pub port: u16,
    pub status_port: u16,
    pub build: &'a str,
    pub needs_alsa: bool,
}

impl ServerFiles<'_> {
    pub fn dockerfile(&self) -> String {
        let name = self.name;
        let alsa = match self.needs_alsa {
            true => {
                "# The server was built with audio devices, so it links ALSA. A server built\n\
                 # without them (Phase 88a) needs nothing here.\n\
                 RUN apt-get update \\\n\
                 \x20 && apt-get install -y --no-install-recommends libasound2 \\\n\
                 \x20 && rm -rf /var/lib/apt/lists/*\n"
            }
            false => "",
        };
        format!(
            "# The {name} dedicated server, written by `ackee package --server --target linux`.\n\
             # Build it from this directory: docker build -t {name}-server:{build} .\n\
             # Run it:  docker run -p {port}:{port}/udp -p {status}:{status} {name}-server:{build}\n\
             FROM debian:bookworm-slim\n\
             {alsa}\
             RUN useradd --system --create-home --home-dir /srv/game --shell /usr/sbin/nologin game\n\
             WORKDIR /srv/game\n\
             COPY --chown=game:game . /srv/game\n\
             RUN chmod 0755 /srv/game/{name}_server\n\
             USER game\n\
             EXPOSE {port}/udp {status}/tcp\n\
             # SIGTERM drains and stops the server cleanly; give it time to write its report.\n\
             STOPSIGNAL SIGTERM\n\
             HEALTHCHECK --interval=10s --timeout=3s --start-period=30s \\\n\
             \x20 CMD [\"/srv/game/{name}_server\", \"--probe\", \"127.0.0.1:{status}\"]\n\
             ENTRYPOINT [\"/srv/game/{name}_server\", \"--config\", \"/srv/game/server.toml\"]\n",
            build = self.build,
            port = self.port,
            status = self.status_port,
        )
    }

    pub fn systemd_unit(&self) -> String {
        let name = self.name;
        format!(
            "# The {name} dedicated server as a systemd service. Put the package in\n\
             # /opt/{name}-server, add the user (useradd --system {name}), copy this file to\n\
             # /etc/systemd/system/ and run: systemctl enable --now {name}-server\n\
             [Unit]\n\
             Description={name} dedicated server\n\
             After=network-online.target\n\
             Wants=network-online.target\n\
             \n\
             [Service]\n\
             Type=simple\n\
             User={name}\n\
             WorkingDirectory=/opt/{name}-server\n\
             ExecStart=/opt/{name}-server/{name}_server --config /opt/{name}-server/server.toml\n\
             Restart=on-failure\n\
             RestartSec=5\n\
             # The server drains on SIGTERM, then writes its report and recording.\n\
             KillSignal=SIGTERM\n\
             TimeoutStopSec=60\n\
             NoNewPrivileges=true\n\
             PrivateTmp=true\n\
             ProtectSystem=strict\n\
             ProtectHome=true\n\
             ReadWritePaths=/opt/{name}-server\n\
             \n\
             [Install]\n\
             WantedBy=multi-user.target\n"
        )
    }

    pub fn agones_fleet(&self) -> String {
        let name = self.name;
        format!(
            "# An Agones fleet of the {name} server. Push the image to a registry the cluster\n\
             # can reach, set `image` below to it, and: kubectl apply -f fleet.yaml\n\
             apiVersion: agones.dev/v1\n\
             kind: Fleet\n\
             metadata:\n\
             \x20 name: {name}\n\
             spec:\n\
             \x20 replicas: 2\n\
             \x20 template:\n\
             \x20   spec:\n\
             \x20     ports:\n\
             \x20       - name: game\n\
             \x20         portPolicy: Dynamic\n\
             \x20         containerPort: {port}\n\
             \x20         protocol: UDP\n\
             \x20     health:\n\
             \x20       initialDelaySeconds: 10\n\
             \x20       periodSeconds: 5\n\
             \x20       failureThreshold: 3\n\
             \x20     template:\n\
             \x20       spec:\n\
             \x20         containers:\n\
             \x20           - name: {name}-server\n\
             \x20             image: {name}-server:{build}\n\
             \x20             args: [\"--config\", \"/srv/game/server.toml\", \"--fleet\", \"agones\"]\n\
             \x20             readinessProbe:\n\
             \x20               httpGet:\n\
             \x20                 path: /readyz\n\
             \x20                 port: {status}\n\
             \x20             resources:\n\
             \x20               requests:\n\
             \x20                 cpu: 500m\n\
             \x20                 memory: 512Mi\n",
            port = self.port,
            status = self.status_port,
            build = self.build,
        )
    }

    pub fn readme(&self) -> String {
        let name = self.name;
        format!(
            "{name}: dedicated server for Linux (x86-64)\n\
             \n\
             Run it here:   ./{name}_server            (reads server.toml beside it)\n\
             Players join on UDP port {port}. The status endpoint is on TCP port {status}:\n\
             \x20 /healthz  alive          /readyz   taking players\n\
             \x20 /status   players and tick time (JSON)   /metrics  Prometheus text\n\
             It is read-only; keep the port off the public internet unless something there\n\
             must reach it.\n\
             \n\
             Connect tokens: by default only clients with a token signed by a backend key\n\
             (--token-key FILE) may join; --insecure lets anyone in, for a LAN.\n\
             \n\
             Container:     docker build -t {name}-server:{build} .\n\
             \x20              docker run -p {port}:{port}/udp -p {status}:{status} {name}-server:{build}\n\
             systemd:       see {name}-server.service\n\
             Agones:        see agones/fleet.yaml (the server says ready, healthy, its player\n\
             \x20              count and its shutdown through the Agones sidecar)\n\
             \n\
             SIGTERM drains the server (no longer ready; --drain-seconds for players to leave)\n\
             and stops it cleanly.\n",
            port = self.port,
            status = self.status_port,
            build = self.build,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn files(needs_alsa: bool) -> ServerFiles<'static> {
        ServerFiles {
            name: "arena",
            port: 7777,
            status_port: 7778,
            build: "arena-20261026",
            needs_alsa,
        }
    }

    #[test]
    fn the_dockerfile_runs_the_server_as_a_user_with_a_health_check() {
        let text = files(false).dockerfile();
        assert!(text.contains("FROM debian:bookworm-slim\n"));
        assert!(text.contains("USER game\n"));
        assert!(text.contains("EXPOSE 7777/udp 7778/tcp\n"));
        assert!(text.contains("STOPSIGNAL SIGTERM\n"));
        assert!(text.contains("\"--probe\", \"127.0.0.1:7778\""));
        assert!(text.contains(
            "ENTRYPOINT [\"/srv/game/arena_server\", \"--config\", \"/srv/game/server.toml\"]"
        ));
        assert!(!text.contains("libasound2"));
        assert!(
            files(true)
                .dockerfile()
                .contains("install -y --no-install-recommends libasound2")
        );
    }

    #[test]
    fn the_unit_and_the_fleet_name_the_game_and_its_ports() {
        let unit = files(false).systemd_unit();
        assert!(unit.contains(
            "ExecStart=/opt/arena-server/arena_server --config /opt/arena-server/server.toml\n"
        ));
        assert!(unit.contains("KillSignal=SIGTERM\n"));
        assert!(unit.contains("[Install]\nWantedBy=multi-user.target\n"));
        let fleet = files(false).agones_fleet();
        assert!(fleet.contains("kind: Fleet\n"));
        assert!(fleet.contains("\n          containerPort: 7777\n          protocol: UDP\n"));
        assert!(fleet.contains("\"--fleet\", \"agones\""));
        assert!(fleet.contains("            image: arena-server:arena-20261026\n"));
        assert!(fleet.contains("                port: 7778\n"));
        // Every line of the YAML is indented by spaces, never tabs.
        assert!(!fleet.contains('\t'));
    }

    #[test]
    fn linux_binaries_are_told_from_others() {
        let mut elf = vec![0u8; 64];
        elf[..4].copy_from_slice(b"\x7fELF");
        elf[4] = 2;
        elf[5] = 1;
        elf[18] = 62;
        assert!(is_linux_x86_64(&elf));
        let mut arm = elf.clone();
        arm[18] = 183;
        assert!(!is_linux_x86_64(&arm));
        assert!(!is_linux_x86_64(
            b"MZ\x90\x00 a Windows program and then some"
        ));
        elf.extend_from_slice(b"\0libasound.so.2\0");
        assert!(links_alsa(&elf));
        assert!(!links_alsa(&arm));
    }
}
