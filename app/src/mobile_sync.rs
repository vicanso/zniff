//! Mobile <-> Desktop pairing, device registry, mDNS lifecycle, and sync orchestration.

use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime};

use serde::{Deserialize, Serialize};
use zniff_core::ca::Ca;
use zniff_core::proxy::Hub;

use crate::config::SavedProfile;
use crate::mobile_sync_flows::{
    FlowTracking, apply_body_upload_inner, apply_flow_batch_inner, queue_body_request,
};
use crate::mobile_sync_rules::{apply_rules_state, export_rules_state};
use crate::mobile_sync_store::{
    PairedDeviceRecord, PersistedSyncStore, constant_time_str, default_candidate_ips,
    load_or_init_store, new_uuid_v4, normalize_six_digit_pin, pct_decode, pct_encode, random_hex,
    random_six_digit_code, sanitize_device_name, sanitize_platform, save_store, sha256_hex,
    store_path_for, unix_secs,
};

pub use crate::mobile_sync_flows::{
    MAX_SYNC_BATCH_BYTES, MAX_SYNC_BODY_BYTES, SyncApiError, SyncBodyUpload, SyncFlowAck,
    SyncFlowBatch, SyncFlowDelta, encode_sync_flows_ndjson, parse_sync_flow_batch,
};
#[cfg(test)]
pub use crate::mobile_sync_rules::filter_portable_rules;
pub use crate::mobile_sync_rules::{SyncRulesApplyResult, SyncRulesExport, SyncRulesUpdate};
#[cfg(any(test, feature = "desktop"))]
pub use crate::mobile_sync_store::ca_fingerprint_colon;
pub use crate::mobile_sync_store::{
    ca_fingerprint_hex, desktop_device_name, format_device_label, parse_bearer_token,
};

pub const PAIR_TOKEN_TTL: Duration = Duration::from_secs(300);
pub const MAX_PAIRED_DEVICES: usize = 32;
pub const MAX_PENDING_PAIR_TOKENS: usize = 4;
pub const MAX_PAIR_CODE_ATTEMPTS: u8 = 5;

pub type BodyRequestCallback = Arc<dyn Fn(&str, u64) + Send + Sync>;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingPayload {
    pub v: u8,
    pub instance_id: String,
    pub device_name: String,
    pub ips: Vec<String>,
    pub proxy_port: u16,
    pub control_port: u16,
    pub pair_token: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub pair_code: String,
    pub ca_fingerprint: String,
    pub expires_at: u64,
}

impl PairingPayload {
    /// Returns the 6-digit PIN grouped as `XXX YYY` for desktop display.
    pub fn formatted_pair_code(&self) -> String {
        if self.pair_code.len() == 6 {
            format!("{} {}", &self.pair_code[..3], &self.pair_code[3..])
        } else {
            self.pair_code.clone()
        }
    }

    /// Encodes this pairing payload as a compact `zniff://pair?...` URI for QR codes.
    pub fn to_uri(&self) -> String {
        let ips = self.ips.join(",");
        let mut uri = format!(
            "zniff://pair?v={}&id={}&name={}&ips={}&port={}&ctrl={}&token={}&fp={}&exp={}",
            self.v,
            pct_encode(&self.instance_id),
            pct_encode(&self.device_name),
            pct_encode(&ips),
            self.proxy_port,
            self.control_port,
            pct_encode(&self.pair_token),
            pct_encode(&self.ca_fingerprint),
            self.expires_at,
        );
        if !self.pair_code.is_empty() {
            uri.push_str("&code=");
            uri.push_str(&pct_encode(&self.pair_code));
        }
        uri
    }

    /// Parses a `zniff://pair?...` URI back into a [`PairingPayload`].
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_uri(uri: &str) -> Option<Self> {
        let rest = uri.trim().strip_prefix("zniff://pair?")?;
        let mut v = 0_u8;
        let mut instance_id = String::new();
        let mut device_name = String::new();
        let mut ips = Vec::new();
        let mut proxy_port = 0_u16;
        let mut control_port = 0_u16;
        let mut pair_token = String::new();
        let mut pair_code = String::new();
        let mut ca_fingerprint = String::new();
        let mut expires_at = 0_u64;
        for pair in rest.split('&').filter(|p| !p.is_empty()) {
            let (k, val) = pair.split_once('=').unwrap_or((pair, ""));
            let decoded = pct_decode(val);
            match k {
                "v" => v = decoded.parse().unwrap_or(0),
                "id" => instance_id = decoded,
                "name" => device_name = decoded,
                "ips" => {
                    ips = decoded
                        .split(',')
                        .map(str::trim)
                        .filter(|s| !s.is_empty())
                        .map(ToOwned::to_owned)
                        .collect();
                }
                "port" => proxy_port = decoded.parse().unwrap_or(0),
                "ctrl" => control_port = decoded.parse().unwrap_or(0),
                "token" => pair_token = decoded,
                "code" => pair_code = normalize_six_digit_pin(&decoded).unwrap_or_default(),
                "fp" => ca_fingerprint = decoded,
                "exp" => expires_at = decoded.parse().unwrap_or(0),
                _ => {}
            }
        }
        if v != 1 || instance_id.is_empty() || pair_token.is_empty() || proxy_port == 0 {
            return None;
        }
        if control_port == 0 {
            control_port = proxy_port;
        }
        Some(Self {
            v,
            instance_id,
            device_name,
            ips,
            proxy_port,
            control_port,
            pair_token,
            pair_code,
            ca_fingerprint,
            expires_at,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairedDevicePublic {
    pub device_id: String,
    pub device_name: String,
    pub device_label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub platform: String,
    pub paired_at: u64,
    pub last_seen_at: u64,
}

#[derive(Debug, Clone)]
struct PendingPairToken {
    token: String,
    code: String,
    expires_at: SystemTime,
    used: bool,
    failed_attempts: u8,
}

#[derive(Debug, Clone, Default, Deserialize)]
pub struct PairExchangeRequest {
    #[serde(default, alias = "token")]
    pub pair_token: String,
    #[serde(default, alias = "code")]
    pub pair_code: String,
    #[serde(default, alias = "name")]
    pub device_name: String,
    #[serde(default)]
    pub platform: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairExchangeResponse {
    pub ok: bool,
    pub device_id: String,
    pub device_name: String,
    pub device_label: String,
    pub device_token: String,
    pub instance_id: String,
    pub desktop_name: String,
    pub proxy_port: u16,
    pub sync_port: u16,
    pub control_port: u16,
    pub ca_fingerprint: String,
    #[serde(default)]
    pub candidate_hosts: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PairErrorKind {
    BadRequest,
    Invalid,
    Expired,
    Used,
}

#[derive(Debug, Clone)]
pub struct PairError {
    pub kind: PairErrorKind,
    pub message: &'static str,
}

impl PairError {
    pub fn status(&self) -> (u16, &'static str) {
        match self.kind {
            PairErrorKind::BadRequest => (400, "Bad Request"),
            PairErrorKind::Invalid | PairErrorKind::Expired | PairErrorKind::Used => {
                (401, "Unauthorized")
            }
        }
    }

    pub fn code(&self) -> &'static str {
        match self.kind {
            PairErrorKind::BadRequest => "bad_request",
            PairErrorKind::Invalid => "invalid",
            PairErrorKind::Expired => "expired",
            PairErrorKind::Used => "used",
        }
    }
}

/// Manages paired mobile devices, one-time pairing tokens, incremental sync state, and mDNS.
pub struct MobileSyncManager {
    ca_dir: PathBuf,
    store_path: PathBuf,
    store: Mutex<PersistedSyncStore>,
    pending_tokens: Mutex<Vec<PendingPairToken>>,
    flows: Mutex<FlowTracking>,
    presets: Mutex<Vec<SavedProfile>>,
    body_cb: Mutex<Option<BodyRequestCallback>>,
    mdns: Mutex<Option<crate::mobile_mdns::MdnsAdvertiser>>,
    mdns_port: Mutex<Option<u16>>,
    active_pairing: Mutex<Option<PairingPayload>>,
}

impl MobileSyncManager {
    pub fn new(ca_dir: PathBuf) -> Self {
        let store_path = store_path_for(&ca_dir);
        let store = load_or_init_store(&store_path);
        Self {
            ca_dir,
            store_path,
            store: Mutex::new(store),
            pending_tokens: Mutex::new(Vec::new()),
            flows: Mutex::new(FlowTracking::default()),
            presets: Mutex::new(Vec::new()),
            body_cb: Mutex::new(None),
            mdns: Mutex::new(None),
            mdns_port: Mutex::new(None),
            active_pairing: Mutex::new(None),
        }
    }

    pub fn instance_id(&self) -> String {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .instance_id
            .clone()
    }

    pub fn set_presets(&self, presets: &[SavedProfile]) {
        *self.presets.lock().unwrap_or_else(|e| e.into_inner()) = presets.to_vec();
    }

    pub fn presets(&self) -> Vec<SavedProfile> {
        let current = self
            .presets
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        if !current.is_empty() || zniff_core::is_test_isolation() {
            return current;
        }
        crate::config::load_mode(&self.ca_dir, crate::config::is_dev_mode()).saved_profiles
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub fn set_body_request_callback(&self, cb: BodyRequestCallback) {
        *self.body_cb.lock().unwrap_or_else(|e| e.into_inner()) = Some(cb);
    }

    pub fn begin_pairing(
        &self,
        ips: Vec<String>,
        proxy_port: u16,
        control_port: u16,
        ca: &Ca,
        ttl: Duration,
    ) -> PairingPayload {
        let now = SystemTime::now();
        let token = format!("znf_pair_{}", random_hex(16));
        let expires_at = now + ttl;
        let exp_secs = unix_secs(expires_at);
        let pair_code = {
            let mut pending = self
                .pending_tokens
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            pending.retain(|item| !item.used && now < item.expires_at);
            while pending.len() >= MAX_PENDING_PAIR_TOKENS {
                pending.remove(0);
            }
            let mut candidate = random_six_digit_code();
            for _ in 0..8 {
                if !pending.iter().any(|item| item.code == candidate) {
                    break;
                }
                candidate = random_six_digit_code();
            }
            pending.push(PendingPairToken {
                token: token.clone(),
                code: candidate.clone(),
                expires_at,
                used: false,
                failed_attempts: 0,
            });
            candidate
        };
        let clean_ips: Vec<String> = ips
            .into_iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect();
        let payload = PairingPayload {
            v: 1,
            instance_id: self.instance_id(),
            device_name: desktop_device_name(),
            ips: if clean_ips.is_empty() {
                default_candidate_ips()
            } else {
                clean_ips
            },
            proxy_port,
            control_port: if control_port == 0 {
                proxy_port
            } else {
                control_port
            },
            pair_token: token,
            pair_code,
            ca_fingerprint: ca_fingerprint_hex(ca),
            expires_at: exp_secs,
        };
        *self
            .active_pairing
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = Some(payload.clone());
        payload
    }

    pub fn active_pairing(&self) -> Option<PairingPayload> {
        let now_secs = unix_secs(SystemTime::now());
        let mut slot = self
            .active_pairing
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let valid = slot
            .as_ref()
            .is_some_and(|p| p.expires_at > now_secs && self.is_pair_token_pending(&p.pair_token));
        if !valid {
            *slot = None;
        }
        slot.clone()
    }

    fn is_pair_token_pending(&self, token: &str) -> bool {
        let now = SystemTime::now();
        self.pending_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|item| {
                !item.used && now < item.expires_at && constant_time_str(&item.token, token)
            })
    }

    fn consume_pair_token(&self, presented: &str, now: SystemTime) -> Result<(), PairError> {
        let mut pending = self
            .pending_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let Some(slot) = pending
            .iter_mut()
            .find(|item| constant_time_str(&item.token, presented))
        else {
            return Err(PairError {
                kind: PairErrorKind::Invalid,
                message: "invalid pair_token",
            });
        };
        if slot.used {
            return Err(PairError {
                kind: PairErrorKind::Used,
                message: "pair_token already used",
            });
        }
        if now >= slot.expires_at {
            return Err(PairError {
                kind: PairErrorKind::Expired,
                message: "pair_token expired",
            });
        }
        slot.used = true;
        Ok(())
    }

    fn consume_pair_code(
        &self,
        presented_code: &str,
        now: SystemTime,
    ) -> Result<String, PairError> {
        let mut pending = self
            .pending_tokens
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let mut matched_idx = None;
        for (idx, item) in pending.iter().enumerate() {
            if !item.used && now < item.expires_at && constant_time_str(&item.code, presented_code)
            {
                matched_idx = Some(idx);
                break;
            }
        }
        if let Some(idx) = matched_idx {
            let slot = &mut pending[idx];
            if slot.failed_attempts >= MAX_PAIR_CODE_ATTEMPTS {
                slot.used = true;
                return Err(PairError {
                    kind: PairErrorKind::Invalid,
                    message: "too many failed pair_code attempts; refresh pairing code",
                });
            }
            slot.used = true;
            return Ok(slot.token.clone());
        }

        let mut active_count = 0usize;
        let mut locked_now = false;
        for item in pending.iter_mut() {
            if !item.used && now < item.expires_at {
                active_count += 1;
                item.failed_attempts = item.failed_attempts.saturating_add(1);
                if item.failed_attempts >= MAX_PAIR_CODE_ATTEMPTS {
                    item.used = true;
                    locked_now = true;
                }
            }
        }
        if active_count > 0 {
            return Err(PairError {
                kind: PairErrorKind::Invalid,
                message: if locked_now {
                    "too many failed pair_code attempts; refresh pairing code"
                } else {
                    "invalid pair_code"
                },
            });
        }
        if let Some(hist) = pending
            .iter()
            .rev()
            .find(|item| constant_time_str(&item.code, presented_code))
        {
            if hist.failed_attempts >= MAX_PAIR_CODE_ATTEMPTS {
                return Err(PairError {
                    kind: PairErrorKind::Invalid,
                    message: "too many failed pair_code attempts; refresh pairing code",
                });
            }
            if hist.used {
                return Err(PairError {
                    kind: PairErrorKind::Used,
                    message: "pair_code already used",
                });
            }
            if now >= hist.expires_at {
                return Err(PairError {
                    kind: PairErrorKind::Expired,
                    message: "pair_code expired",
                });
            }
        }
        Err(PairError {
            kind: PairErrorKind::Invalid,
            message: "invalid pair_code",
        })
    }

    pub fn exchange_pairing(
        &self,
        req: PairExchangeRequest,
        ca: &Ca,
        proxy_port: u16,
        control_port: u16,
    ) -> Result<PairExchangeResponse, PairError> {
        let now = SystemTime::now();
        let token_raw = req.pair_token.trim();
        let code_raw = req.pair_code.trim();
        let consumed_token = if !token_raw.is_empty() {
            self.consume_pair_token(token_raw, now)?;
            token_raw.to_string()
        } else if !code_raw.is_empty() {
            let Some(pin) = normalize_six_digit_pin(code_raw) else {
                return Err(PairError {
                    kind: PairErrorKind::BadRequest,
                    message: "pair_code must be 6 digits",
                });
            };
            self.consume_pair_code(&pin, now)?
        } else {
            return Err(PairError {
                kind: PairErrorKind::BadRequest,
                message: "pair_token or pair_code is required",
            });
        };

        let device_name = sanitize_device_name(&req.device_name);
        let platform = sanitize_platform(&req.platform);
        let device_id = new_uuid_v4();
        let device_token = format!("znf_dev_{}", random_hex(32));
        let token_hash = sha256_hex(device_token.as_bytes());
        let now_secs = unix_secs(now);
        let instance_id = {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            while store.devices.len() >= MAX_PAIRED_DEVICES {
                store.devices.remove(0);
            }
            store.devices.push(PairedDeviceRecord {
                device_id: device_id.clone(),
                device_name: device_name.clone(),
                platform,
                token_hash,
                paired_at: now_secs,
                last_seen_at: now_secs,
            });
            let _ = save_store(&self.store_path, &store);
            store.instance_id.clone()
        };
        let mut active = self
            .active_pairing
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if active
            .as_ref()
            .is_some_and(|p| constant_time_str(&p.pair_token, &consumed_token))
        {
            *active = None;
        }
        let candidate_hosts = crate::lan_addrs::order_usb_first_hosts(
            &crate::mobile_sync_store::default_candidate_ips(),
        );
        Ok(PairExchangeResponse {
            ok: true,
            device_id,
            device_name: device_name.clone(),
            device_label: format_device_label(&device_name),
            device_token,
            instance_id,
            desktop_name: desktop_device_name(),
            proxy_port,
            sync_port: proxy_port,
            control_port: if control_port == 0 {
                proxy_port
            } else {
                control_port
            },
            ca_fingerprint: ca_fingerprint_hex(ca),
            candidate_hosts,
        })
    }

    pub fn authenticate_bearer(&self, auth_header: Option<&str>) -> Option<PairedDevicePublic> {
        let token = parse_bearer_token(auth_header?)?;
        self.authenticate_raw_token(token)
    }

    pub fn authenticate_raw_token(&self, token: &str) -> Option<PairedDevicePublic> {
        let trimmed = token.trim();
        if trimmed.is_empty() || trimmed.bytes().any(|b| b.is_ascii_whitespace()) {
            return None;
        }
        let candidate_hash = sha256_hex(trimmed.as_bytes());
        let now_secs = unix_secs(SystemTime::now());
        let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
        let rec = store
            .devices
            .iter_mut()
            .find(|item| constant_time_str(&item.token_hash, &candidate_hash))?;
        rec.last_seen_at = now_secs;
        Some(rec.to_public())
    }

    pub fn list_devices(&self) -> Vec<PairedDevicePublic> {
        self.store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .devices
            .iter()
            .map(PairedDeviceRecord::to_public)
            .collect()
    }

    pub fn revoke_device(&self, device_id: &str) -> bool {
        let clean = device_id.trim();
        if clean.is_empty() {
            return false;
        }
        let removed = {
            let mut store = self.store.lock().unwrap_or_else(|e| e.into_inner());
            let before = store.devices.len();
            store.devices.retain(|d| d.device_id != clean);
            let changed = store.devices.len() != before;
            if changed {
                let _ = save_store(&self.store_path, &store);
            }
            changed
        };
        if removed {
            self.flows
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove_device(clean);
        }
        removed
    }

    pub fn apply_flow_batch(
        &self,
        hub: &Hub,
        device: &PairedDevicePublic,
        batch: SyncFlowBatch,
    ) -> SyncFlowAck {
        let mut tracking = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        apply_flow_batch_inner(&mut tracking, hub, device, batch)
    }

    pub fn request_body_for_local_flow(&self, local_id: u64) -> Option<(String, u64)> {
        let mut tracking = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        let cb_guard = self.body_cb.lock().unwrap_or_else(|e| e.into_inner());
        queue_body_request(&mut tracking, cb_guard.as_ref(), local_id)
    }

    pub fn pending_bodies(&self, device_id: &str) -> Vec<u64> {
        self.flows
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .pending_bodies
            .get(device_id)
            .cloned()
            .unwrap_or_default()
    }

    pub fn apply_body_upload(
        &self,
        hub: &Hub,
        device: &PairedDevicePublic,
        upload: SyncBodyUpload,
    ) -> Result<u64, SyncApiError> {
        let mut tracking = self.flows.lock().unwrap_or_else(|e| e.into_inner());
        apply_body_upload_inner(&mut tracking, hub, device, upload)
    }

    pub fn export_rules(&self, hub: &Hub) -> SyncRulesExport {
        export_rules_state(self, hub)
    }

    pub fn apply_rules_update(&self, hub: &Hub, update: SyncRulesUpdate) -> SyncRulesApplyResult {
        apply_rules_state(self, hub, update)
    }

    pub fn ensure_mdns_for_listen(&self, listen: &str, ips: &[Ipv4Addr]) {
        if zniff_core::is_test_isolation() {
            return;
        }
        let Some((host, port_str)) = listen.rsplit_once(':') else {
            self.stop_mdns();
            return;
        };
        let Ok(port) = port_str.parse::<u16>() else {
            self.stop_mdns();
            return;
        };
        if port == 0 || host != "0.0.0.0" {
            self.stop_mdns();
            return;
        }
        let info = crate::mobile_mdns::MdnsServiceInfo {
            instance_id: self.instance_id(),
            device_name: desktop_device_name(),
            port,
            ips: ips.to_vec(),
        };
        let mut port_guard = self.mdns_port.lock().unwrap_or_else(|e| e.into_inner());
        let mut mdns_guard = self.mdns.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(existing) = mdns_guard.as_ref()
            && *port_guard == Some(port)
        {
            existing.update(info);
            return;
        }
        *mdns_guard = Some(crate::mobile_mdns::MdnsAdvertiser::start(info));
        *port_guard = Some(port);
    }

    pub fn stop_mdns(&self) {
        *self.mdns_port.lock().unwrap_or_else(|e| e.into_inner()) = None;
        if let Some(adv) = self.mdns.lock().unwrap_or_else(|e| e.into_inner()).take() {
            adv.stop();
        }
    }
}

impl Drop for MobileSyncManager {
    fn drop(&mut self) {
        self.stop_mdns();
    }
}
