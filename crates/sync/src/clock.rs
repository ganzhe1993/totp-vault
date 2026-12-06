use crate::model::Hlc;

/// 可注入的时间源。
pub trait Clock {
    fn now_ms(&self) -> i64;
}

/// 测试时钟；用 `Mutex<i64>` 支持 `&self` 读取与拨动。
#[derive(Debug, Default)]
pub struct TestClock {
    now_ms: std::sync::Mutex<i64>,
}

impl TestClock {
    pub fn new(now_ms: i64) -> Self {
        Self {
            now_ms: std::sync::Mutex::new(now_ms),
        }
    }

    pub fn set(&self, now_ms: i64) {
        *self.now_ms.lock().unwrap() = now_ms;
    }

    pub fn advance(&self, delta_ms: i64) {
        let mut guard = self.now_ms.lock().unwrap();
        *guard = guard.saturating_add(delta_ms);
    }

    pub fn value(&self) -> i64 {
        *self.now_ms.lock().unwrap()
    }
}

impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.value()
    }
}

/// 混合逻辑时钟。设备 id 由构造参数固定，参与 HLC 的全序 tie-break。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HlcClock {
    device_id: String,
}

impl HlcClock {
    pub fn new(device_id: impl Into<String>) -> Self {
        Self {
            device_id: device_id.into(),
        }
    }

    pub fn device_id(&self) -> &str {
        &self.device_id
    }

    /// 本地事件：
    /// `wall = max(now, last.wall)`，同一毫秒则 `ctr = last.ctr + 1`，否则 0。
    pub fn local(&self, now_ms: i64, last: Option<&Hlc>) -> Hlc {
        let (wall, ctr) = match last {
            Some(last) if last.wall >= now_ms => (last.wall, last.ctr.saturating_add(1)),
            _ => (now_ms, 0),
        };
        Hlc {
            wall,
            ctr,
            dev: self.device_id.clone(),
        }
    }

    /// 收到远端事件：
    /// `wall = max(now, local_last.wall, remote.wall)`；
    /// `ctr = (wall == local_last.wall) ? local_last.ctr + 1 : 0`。
    ///
    /// 注意 ctr 只与 **local_last** 比较，不与 remote.ctr 比较：wall 被推到远端
    /// 那一拍时 ctr 归 0，只有与本地同一毫秒才 +1，否则两设备会产出完全相同的
    /// `(wall, ctr)`，全序退化成偏序。
    pub fn observe(&self, now_ms: i64, local_last: Option<&Hlc>, remote: &Hlc) -> Hlc {
        let mut wall = now_ms.max(remote.wall);
        if let Some(local) = local_last {
            wall = wall.max(local.wall);
        }
        let ctr = match local_last {
            Some(local) if wall == local.wall => local.ctr.saturating_add(1),
            _ => 0,
        };
        Hlc {
            wall,
            ctr,
            dev: self.device_id.clone(),
        }
    }
}
