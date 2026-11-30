//! Workspace-owned window presentation state.
use crate::layout::{LayoutTree, WindowGeometry};
use smithay::desktop::Window;

/// Monotonic compositor identity, independent of protocol object reuse and
/// mutable client/window state. It survives unmap/remap until destruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub u64);

#[derive(Clone)]
pub struct ManagedWindow {
    pub window: Window,
    pub id: WindowId,
    pub workspace: usize,
    pub mapped: bool,
}

/// A workspace owns its client order, persistent tiling tree and fullscreen intent.
pub struct Workspace {
    pub windows: Vec<Window>,
    pub layout: LayoutTree<WindowId>,
    pub fullscreen: Option<Window>,
    pub last_focus: Option<Window>,
    pub floating: FloatingManager,
}

/// 单个浮动窗口的完整状态 (窗口 + 几何 + z 序) — 合并旧 floating/floating_geo/floating_z_order 三 Vec
pub struct FloatingWindow {
    pub window: Window,
    pub geo: WindowGeometry,
    pub z: usize,
}

/// 浮动窗口统一管理 (单一事实源).
/// 旧的 floating / floating_geo / floating_z_order 三个平行 Vec 已合并于此,
/// 消除三处同步; z 用单调递增计数器, z 大 = 上层.
pub struct FloatingManager {
    entries: Vec<FloatingWindow>,
    next_z: usize,
}

impl FloatingManager {
    pub fn new() -> Self {
        Self {
            entries: Vec::new(),
            next_z: 0,
        }
    }

    pub fn contains(&self, w: &Window) -> bool {
        self.entries.iter().any(|f| &f.window == w)
    }

    /// 平铺 → 浮动 (置于最上层)
    pub fn add(&mut self, window: Window, geo: WindowGeometry) {
        let z = self.next_z;
        self.next_z += 1;
        self.entries.push(FloatingWindow { window, geo, z });
    }

    /// 浮动 → 平铺 / 销毁. 返回是否曾浮动.
    pub fn remove(&mut self, w: &Window) -> bool {
        self.take(w).is_some()
    }

    pub fn take(&mut self, w: &Window) -> Option<FloatingWindow> {
        let index = self.entries.iter().position(|f| &f.window == w)?;
        Some(self.entries.remove(index))
    }

    pub fn windows(&self) -> impl Iterator<Item = &Window> {
        self.entries.iter().map(|f| &f.window)
    }

    pub fn geo(&self, w: &Window) -> Option<WindowGeometry> {
        self.entries.iter().find(|f| &f.window == w).map(|f| f.geo)
    }

    /// 可变几何 (移动/缩放用)
    pub fn geo_mut(&mut self, w: &Window) -> Option<&mut WindowGeometry> {
        self.entries
            .iter_mut()
            .find(|f| &f.window == w)
            .map(|f| &mut f.geo)
    }

    /// 更新几何; 不存在则 add (容错, 同旧 set_floating_geo 行为)
    pub fn set_geo(&mut self, w: &Window, geo: WindowGeometry) {
        if let Some(f) = self.entries.iter_mut().find(|f| &f.window == w) {
            f.geo = geo;
        } else {
            let z = self.next_z;
            self.next_z += 1;
            self.entries.push(FloatingWindow {
                window: w.clone(),
                geo,
                z,
            });
        }
    }

    /// 提升到最上层 (bump z)
    pub fn raise(&mut self, w: &Window) {
        if let Some(f) = self.entries.iter_mut().find(|f| &f.window == w) {
            f.z = self.next_z;
            self.next_z += 1;
        }
    }

    /// z 序列表 (z 升序 = 底→顶). 返回所有浮动窗口, 供渲染.
    pub fn z_ordered(&self) -> Vec<&Window> {
        let mut v: Vec<&FloatingWindow> = self.entries.iter().collect();
        v.sort_by_key(|f| f.z);
        v.into_iter().map(|f| &f.window).collect()
    }
}
