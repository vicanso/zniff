//! Android JNI handle adapter (`JniBridgeAdapter`, tested on host) and Android JNI exports.

use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};

use anyhow::{Context, Result, anyhow};

use crate::TunEngine;
use crate::config::TunConfig;

/// Safe handle registry insulating Kotlin/Java callers from raw pointer lifetime hazards.
#[derive(Default)]
pub struct JniHandleRegistry {
    next_id: AtomicI64,
    handles: RwLock<HashMap<i64, Arc<TunEngine>>>,
}

impl JniHandleRegistry {
    pub fn new() -> Self {
        Self {
            next_id: AtomicI64::new(1),
            handles: RwLock::new(HashMap::new()),
        }
    }

    pub fn global() -> &'static Self {
        static REGISTRY: OnceLock<JniHandleRegistry> = OnceLock::new();
        REGISTRY.get_or_init(Self::new)
    }

    /// Creates a [`TunEngine`] from JSON config and registers a monotonic positive handle ID.
    pub fn create(&self, config_json: &str) -> Result<i64> {
        let cfg: TunConfig = serde_json::from_str(config_json).context("invalid TunConfig JSON")?;
        let engine = Arc::new(TunEngine::new(cfg)?);
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).max(1);
        self.handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(id, engine);
        Ok(id)
    }

    fn get(&self, id: i64) -> Result<Arc<TunEngine>> {
        self.handles
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(&id)
            .cloned()
            .ok_or_else(|| anyhow!("unknown or destroyed zniff-tun handle {id}"))
    }

    pub fn start(&self, id: i64) -> Result<()> {
        self.get(id)?.start()
    }

    #[cfg(unix)]
    pub fn start_fd(&self, id: i64, tun_fd: i32, take_ownership: bool) -> Result<()> {
        self.get(id)?.start_fd(tun_fd, take_ownership, false)
    }

    pub fn stop(&self, id: i64) -> Result<()> {
        self.get(id)?.stop();
        Ok(())
    }

    pub fn push_packet(&self, id: i64, packet: &[u8]) -> Result<()> {
        self.get(id)?.push_packet(packet)
    }

    pub fn push_owned_packet(&self, id: i64, packet: Vec<u8>) -> Result<()> {
        self.get(id)?.push_owned_packet(packet)
    }

    pub fn pop_packet(&self, id: i64) -> Result<Option<Vec<u8>>> {
        Ok(self.get(id)?.pop_packet())
    }

    pub fn reload_rules(&self, id: i64, payload: &str) -> Result<()> {
        self.get(id)?.reload_rules(payload)
    }

    pub fn set_mode(&self, id: i64, mode_json: &str) -> Result<()> {
        self.get(id)?.set_mode_json(mode_json)
    }

    pub fn clear_ring(&self, id: i64) -> Result<()> {
        self.get(id)?.clear_ring()
    }

    pub fn report_memory(&self, id: i64, available_bytes: i64, rss_bytes: i64) -> Result<bool> {
        let avail = (available_bytes >= 0).then_some(available_bytes as u64);
        let rss = (rss_bytes > 0).then_some(rss_bytes as u64);
        Ok(self.get(id)?.report_memory_pressure_opt(avail, rss))
    }

    pub fn stats_json(&self, id: i64) -> Result<String> {
        let stats = self.get(id)?.stats();
        Ok(serde_json::to_string(&stats)?)
    }

    pub fn destroy(&self, id: i64) -> Result<()> {
        let engine = self
            .handles
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&id)
            .ok_or_else(|| anyhow!("unknown or destroyed zniff-tun handle {id}"))?;
        engine.stop();
        Ok(())
    }
}

#[cfg(target_os = "android")]
mod android_exports {
    use jni::EnvUnowned;
    use jni::errors::ThrowRuntimeExAndDefault;
    use jni::objects::{JByteArray, JClass, JString};
    use jni::sys::{jboolean, jint, jlong};

    use super::JniHandleRegistry;

    fn to_jni_err<T>(res: anyhow::Result<T>) -> jni::errors::Result<T> {
        res.map_err(|err| {
            let msg = format!("{err:#}");
            log::error!("zniff-tun JNI error: {msg}");
            jni::errors::Error::ParseFailed(msg)
        })
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeCreate<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        config_json: JString<'caller>,
    ) -> jlong {
        env.with_env(|env| -> jni::errors::Result<jlong> {
            let cfg = config_json.try_to_string(env)?;
            to_jni_err(JniHandleRegistry::global().create(&cfg))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeStart<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) {
        env.with_env(|_env| -> jni::errors::Result<()> {
            to_jni_err(JniHandleRegistry::global().start(handle))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeStartFd<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
        tun_fd: jint,
        take_ownership: jboolean,
    ) {
        env.with_env(|_env| -> jni::errors::Result<()> {
            to_jni_err(JniHandleRegistry::global().start_fd(handle, tun_fd, take_ownership))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeStop<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) {
        env.with_env(|_env| -> jni::errors::Result<()> {
            to_jni_err(JniHandleRegistry::global().stop(handle))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativePushPacket<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
        packet: JByteArray<'caller>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let len = packet.len(env)?;
            if len == 0 {
                return Ok(());
            }
            let mut bytes = vec![0u8; len];
            // SAFETY: `i8` and `u8` share size (1) and alignment (1); `bytes` is exclusively owned.
            let i8_view =
                unsafe { std::slice::from_raw_parts_mut(bytes.as_mut_ptr().cast::<i8>(), len) };
            packet.get_region(env, 0, i8_view)?;
            to_jni_err(JniHandleRegistry::global().push_owned_packet(handle, bytes))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativePopPacket<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) -> JByteArray<'caller> {
        env.with_env(|env| -> jni::errors::Result<JByteArray<'caller>> {
            match to_jni_err(JniHandleRegistry::global().pop_packet(handle))? {
                Some(pkt) => env.byte_array_from_slice(&pkt),
                None => Ok(JByteArray::default()),
            }
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeReloadRules<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
        payload: JString<'caller>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let text = payload.try_to_string(env)?;
            to_jni_err(JniHandleRegistry::global().reload_rules(handle, &text))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeSetMode<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
        mode_json: JString<'caller>,
    ) {
        env.with_env(|env| -> jni::errors::Result<()> {
            let json = mode_json.try_to_string(env)?;
            to_jni_err(JniHandleRegistry::global().set_mode(handle, &json))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeClearRing<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) {
        env.with_env(|_env| -> jni::errors::Result<()> {
            to_jni_err(JniHandleRegistry::global().clear_ring(handle))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeReportMemory<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
        available_bytes: jlong,
        rss_bytes: jlong,
    ) -> jboolean {
        env.with_env(|_env| -> jni::errors::Result<jboolean> {
            to_jni_err(JniHandleRegistry::global().report_memory(
                handle,
                available_bytes,
                rss_bytes,
            ))
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeStatsJson<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) -> JString<'caller> {
        env.with_env(|env| -> jni::errors::Result<JString<'caller>> {
            let json = to_jni_err(JniHandleRegistry::global().stats_json(handle))?;
            JString::from_str(env, json)
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }

    #[unsafe(no_mangle)]
    pub extern "system" fn Java_dev_zniff_tun_ZniffTunBridge_nativeDestroy<'caller>(
        mut env: EnvUnowned<'caller>,
        _class: JClass<'caller>,
        handle: jlong,
    ) {
        env.with_env(|_env| -> jni::errors::Result<()> {
            let _ = JniHandleRegistry::global().destroy(handle);
            Ok(())
        })
        .resolve::<ThrowRuntimeExAndDefault>()
    }
}
