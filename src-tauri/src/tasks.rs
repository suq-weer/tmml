//! Installation attempts and exclusive instance targets share one atomic registry.
use std::{
    collections::HashMap,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, LazyLock, Mutex,
    },
};

#[derive(Default)]
struct Registry {
    attempts: HashMap<String, (String, Arc<AtomicBool>)>,
}

impl Registry {
    fn register(&mut self, id: &str, target: &str, cancel: Arc<AtomicBool>) -> Result<(), String> {
        if id.trim().is_empty() {
            return Err("安装任务 ID 不能为空".into());
        }
        if self.attempts.contains_key(id) {
            return Err("该任务已提交".into());
        }
        if self.attempts.values().any(|(active, _)| active == target) {
            return Err("该实例已有安装任务，请等待完成或取消后重试".into());
        }
        self.attempts.insert(id.into(), (target.into(), cancel));
        Ok(())
    }

    fn release(&mut self, id: &str, cancel: &Arc<AtomicBool>) {
        if self
            .attempts
            .get(id)
            .is_some_and(|(_, flag)| Arc::ptr_eq(flag, cancel))
        {
            self.attempts.remove(id);
        }
    }
}

static TASKS: LazyLock<Mutex<Registry>> = LazyLock::new(|| Mutex::new(Registry::default()));

/// Held through terminal event emission; dropping also cleans up on unwinding.
pub(crate) struct Registration {
    id: String,
    pub cancel: Arc<AtomicBool>,
}

pub(crate) fn register(id: &str, target: &str) -> Result<Registration, String> {
    let cancel = Arc::new(AtomicBool::new(false));
    TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .register(id, target, cancel.clone())?;
    Ok(Registration {
        id: id.into(),
        cancel,
    })
}

pub(crate) fn cancel(id: &str) {
    if let Some((_, flag)) = TASKS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .attempts
        .get(id)
    {
        flag.store(true, Ordering::Relaxed);
    }
}

impl Drop for Registration {
    fn drop(&mut self) {
        TASKS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .release(&self.id, &self.cancel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn flag() -> Arc<AtomicBool> {
        Arc::new(AtomicBool::new(false))
    }

    #[test]
    fn target_exclusion_and_retry_after_terminal() {
        let mut tasks = Registry::default();
        let first = flag();
        tasks
            .register("vanilla-attempt", "instance", first.clone())
            .unwrap();
        assert!(tasks
            .register("content-attempt", "instance", flag())
            .is_err());
        tasks
            .register("parallel", "other-instance", flag())
            .unwrap();
        tasks.release("vanilla-attempt", &first);
        tasks.register("retry-attempt", "instance", flag()).unwrap();
    }

    #[test]
    fn duplicate_empty_and_stale_cleanup() {
        let mut tasks = Registry::default();
        let current = flag();
        assert!(tasks.register("  ", "target", flag()).is_err());
        tasks
            .register("attempt", "target", current.clone())
            .unwrap();
        assert!(tasks.register("attempt", "other", flag()).is_err());
        tasks.release("attempt", &flag());
        assert!(tasks.attempts.contains_key("attempt"));
        tasks.release("attempt", &current);
        assert!(tasks.attempts.is_empty());
    }
}
