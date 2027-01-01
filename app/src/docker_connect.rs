//! Pure-Rust Docker and container proxy/CA snippet builders (`wasm32`-clean).

use crate::present::{proxy_url_for_host, shell_quote};

const CONTAINER_CA_PATH: &str = "/etc/ssl/certs/zniff-ca.crt";
const DEFAULT_PORT: u16 = 8877;

/// Host OS mode controlling whether Linux `host-gateway` mapping flags are included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DockerHostOs {
    #[cfg_attr(
        not(any(feature = "desktop", target_arch = "wasm32", test)),
        allow(dead_code)
    )]
    MacOs,
    #[cfg_attr(not(any(target_os = "windows", test)), allow(dead_code))]
    Windows,
    #[cfg_attr(
        not(any(feature = "desktop", target_arch = "wasm32", test)),
        allow(dead_code)
    )]
    Linux,
}

impl DockerHostOs {
    /// Detects the active host OS (`Linux` on Linux and `wasm32` remote consoles).
    pub const fn detect() -> Self {
        #[cfg(target_os = "macos")]
        {
            Self::MacOs
        }
        #[cfg(target_os = "windows")]
        {
            Self::Windows
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            Self::Linux
        }
    }

    /// True when containers need explicit `--add-host` / `extra_hosts` `host-gateway` resolution.
    pub const fn needs_host_gateway(self) -> bool {
        matches!(self, Self::Linux)
    }
}

/// Parameters for generating container proxy and CA trust snippets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DockerSnippetInput {
    pub port: u16,
    pub proxy_auth: String,
    pub ca_cert_path: String,
    pub host_os: DockerHostOs,
}

impl DockerSnippetInput {
    fn resolved_port(&self) -> u16 {
        if self.port == 0 {
            DEFAULT_PORT
        } else {
            self.port
        }
    }

    fn resolved_ca_path(&self) -> &str {
        let trimmed = self.ca_cert_path.trim();
        if trimmed.is_empty() {
            "./zniff-ca.crt"
        } else {
            trimmed
        }
    }

    /// Container-reachable HTTP proxy URL targeting `host.docker.internal` with escaped `proxy_auth`.
    pub fn proxy_url(&self) -> String {
        proxy_url_for_host(
            "http",
            "host.docker.internal",
            self.resolved_port(),
            &self.proxy_auth,
        )
    }
}

fn yaml_double_quote(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

/// Generates a copy-ready `docker run` command with proxy env vars, CA mount, and Linux gateway mapping.
pub fn docker_run_snippet(input: &DockerSnippetInput) -> String {
    let proxy = input.proxy_url();
    let mount = format!("{}:{CONTAINER_CA_PATH}:ro", input.resolved_ca_path());
    let mut lines = vec!["docker run --rm -it \\".to_string()];
    if input.host_os.needs_host_gateway() {
        lines.push("  --add-host=host.docker.internal:host-gateway \\".to_string());
    }
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        lines.push(format!(
            "  -e {} \\",
            shell_quote(&format!("{key}={proxy}"))
        ));
    }
    for key in ["SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS", "REQUESTS_CA_BUNDLE"] {
        lines.push(format!("  -e {key}={CONTAINER_CA_PATH} \\"));
    }
    lines.push(format!("  -v {} \\", shell_quote(&mount)));
    lines.push("  <image:tag>".to_string());
    lines.join("\n")
}

/// Generates a `docker-compose.yml` service snippet routing outbound HTTP(S) through zniff.
pub fn docker_compose_snippet(input: &DockerSnippetInput) -> String {
    let proxy_yaml = yaml_double_quote(&input.proxy_url());
    let mount_yaml = yaml_double_quote(&format!(
        "{}:{CONTAINER_CA_PATH}:ro",
        input.resolved_ca_path()
    ));
    let mut lines = vec![
        "services:".to_string(),
        "  app:".to_string(),
        "    image: <image:tag>".to_string(),
    ];
    if input.host_os.needs_host_gateway() {
        lines.push("    extra_hosts:".to_string());
        lines.push("      - \"host.docker.internal:host-gateway\"".to_string());
    }
    lines.push("    environment:".to_string());
    for key in ["HTTP_PROXY", "HTTPS_PROXY", "ALL_PROXY"] {
        lines.push(format!("      {key}: {proxy_yaml}"));
    }
    for key in ["SSL_CERT_FILE", "NODE_EXTRA_CA_CERTS", "REQUESTS_CA_BUNDLE"] {
        lines.push(format!("      {key}: \"{CONTAINER_CA_PATH}\""));
    }
    lines.push("    volumes:".to_string());
    lines.push(format!("      - {mount_yaml}"));
    lines.join("\n")
}

/// Generates commands to install `zniff-ca.crt` into common Linux container trust stores or export CA envs.
pub fn docker_ca_trust_snippet(input: &DockerSnippetInput) -> String {
    let ca_host = shell_quote(input.resolved_ca_path());
    format!(
        "# 1) Mount host CA read-only: -v {ca_host}:{CONTAINER_CA_PATH}:ro\n\
         # 2) Debian / Ubuntu / Alpine (root CA store):\n\
         cp {CONTAINER_CA_PATH} /usr/local/share/ca-certificates/zniff-ca.crt && update-ca-certificates\n\
         # 3) RHEL / Fedora / Rocky:\n\
         # cp {CONTAINER_CA_PATH} /etc/pki/ca-trust/source/anchors/zniff-ca.crt && update-ca-trust\n\
         # 4) Runtime env-based trust (no root store rebuild needed):\n\
         export SSL_CERT_FILE={CONTAINER_CA_PATH}\n\
         export NODE_EXTRA_CA_CERTS={CONTAINER_CA_PATH}\n\
         export REQUESTS_CA_BUNDLE={CONTAINER_CA_PATH}"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_input(host_os: DockerHostOs, proxy_auth: &str) -> DockerSnippetInput {
        DockerSnippetInput {
            port: 8877,
            proxy_auth: proxy_auth.to_string(),
            ca_cert_path: "/Users/dev/.zniff/ca.crt".to_string(),
            host_os,
        }
    }

    #[test]
    fn docker_run_and_compose_toggle_linux_host_gateway_cleanly() {
        let mac_run = docker_run_snippet(&sample_input(DockerHostOs::MacOs, ""));
        assert!(!mac_run.contains("--add-host=host.docker.internal:host-gateway"));
        assert!(mac_run.contains("'HTTP_PROXY=http://host.docker.internal:8877'"));
        assert!(mac_run.contains("'HTTPS_PROXY=http://host.docker.internal:8877'"));
        assert!(mac_run.contains("'ALL_PROXY=http://host.docker.internal:8877'"));
        assert!(mac_run.contains("-e SSL_CERT_FILE=/etc/ssl/certs/zniff-ca.crt"));
        assert!(mac_run.contains("-e NODE_EXTRA_CA_CERTS=/etc/ssl/certs/zniff-ca.crt"));
        assert!(mac_run.contains("-e REQUESTS_CA_BUNDLE=/etc/ssl/certs/zniff-ca.crt"));
        assert!(mac_run.contains("'/Users/dev/.zniff/ca.crt:/etc/ssl/certs/zniff-ca.crt:ro'"));

        let win_run = docker_run_snippet(&sample_input(DockerHostOs::Windows, ""));
        assert!(!win_run.contains("--add-host=host.docker.internal:host-gateway"));

        let linux_run = docker_run_snippet(&sample_input(DockerHostOs::Linux, ""));
        assert!(linux_run.contains("--add-host=host.docker.internal:host-gateway"));

        let mac_compose = docker_compose_snippet(&sample_input(DockerHostOs::MacOs, ""));
        assert!(!mac_compose.contains("extra_hosts:"));
        assert!(mac_compose.contains("HTTP_PROXY: \"http://host.docker.internal:8877\""));
        assert!(
            mac_compose.contains("\"/Users/dev/.zniff/ca.crt:/etc/ssl/certs/zniff-ca.crt:ro\"")
        );

        let linux_compose = docker_compose_snippet(&sample_input(DockerHostOs::Linux, ""));
        assert!(
            linux_compose.contains("extra_hosts:\n      - \"host.docker.internal:host-gateway\"")
        );
    }

    #[test]
    fn docker_snippets_escape_proxy_auth_and_special_ca_paths() {
        let input = DockerSnippetInput {
            port: 9090,
            proxy_auth: "u@dev:p@ss:1/2?%".to_string(),
            ca_cert_path: "/tmp/alice's dir/ca.crt".to_string(),
            host_os: DockerHostOs::Linux,
        };
        assert_eq!(
            input.proxy_url(),
            "http://u%40dev:p%40ss%3A1%2F2%3F%25@host.docker.internal:9090"
        );
        let run = docker_run_snippet(&input);
        assert!(run.contains(
            "'HTTP_PROXY=http://u%40dev:p%40ss%3A1%2F2%3F%25@host.docker.internal:9090'"
        ));
        assert!(run.contains("'/tmp/alice'\\''s dir/ca.crt:/etc/ssl/certs/zniff-ca.crt:ro'"));

        let compose = docker_compose_snippet(&input);
        assert!(compose.contains(
            "HTTPS_PROXY: \"http://u%40dev:p%40ss%3A1%2F2%3F%25@host.docker.internal:9090\""
        ));
        assert!(compose.contains("\"/tmp/alice's dir/ca.crt:/etc/ssl/certs/zniff-ca.crt:ro\""));

        let trust = docker_ca_trust_snippet(&input);
        assert!(trust.contains("update-ca-certificates"));
        assert!(trust.contains("update-ca-trust"));
        assert!(trust.contains("export NODE_EXTRA_CA_CERTS=/etc/ssl/certs/zniff-ca.crt"));
        assert!(trust.contains("'/tmp/alice'\\''s dir/ca.crt'"));
    }
}
