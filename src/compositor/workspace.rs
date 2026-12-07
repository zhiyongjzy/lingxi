//! Workspace-owned window presentation state.
use super::outputs::OutputId;
use crate::layout::{LayoutTree, WindowGeometry};
use smithay::desktop::Window;
use std::collections::HashMap;

/// Monotonic compositor identity, independent of protocol object reuse and
/// mutable client/window state. It survives unmap/remap until destruction.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WindowId(pub u64);

#[derive(Clone)]
pub struct ManagedWindow {
    pub window: Window,
    pub id: WindowId,
    pub workspace: usize,
    pub(crate) output: Option<OutputId>,
    pub mapped: bool,
    pub(crate) policy: super::window_policy::WindowPolicy,
}

/// One global workspace owns client order; each output owns its presentation.
pub struct Workspace {
    pub windows: Vec<Window>,
    pub last_focus: Option<Window>,
    pub(crate) layouts: HashMap<Option<OutputId>, OutputLayout>,
    split_ratio: f64,
    inner_gap: f64,
}

pub(crate) struct OutputLayout {
    pub layout: LayoutTree<WindowId>,
    pub fullscreen: Option<Window>,
    pub last_focus: Option<Window>,
    pub floating: FloatingManager,
}

impl OutputLayout {
    fn new(split_ratio: f64, inner_gap: f64) -> Self {
        Self {
            layout: LayoutTree::new(split_ratio, inner_gap),
            fullscreen: None,
            last_focus: None,
            floating: FloatingManager::new(),
        }
    }
}

impl Workspace {
    pub(crate) fn configure_layout_defaults(&mut self, split_ratio: f64, inner_gap: f64) {
        self.split_ratio = split_ratio;
        self.inner_gap = inner_gap;
        for layout in self.layouts.values_mut() {
            layout.layout.set_defaults(split_ratio, inner_gap);
        }
    }
    pub fn new(split_ratio: f64, inner_gap: f64) -> Self {
        let mut layouts = HashMap::new();
        layouts.insert(None, OutputLayout::new(split_ratio, inner_gap));
        Self {
            windows: Vec::new(),
            last_focus: None,
            layouts,
            split_ratio,
            inner_gap,
        }
    }
    pub(crate) fn layout(&self, output: Option<OutputId>) -> Option<&OutputLayout> {
        self.layouts.get(&output)
    }
    pub(crate) fn layout_mut(&mut self, output: Option<OutputId>) -> &mut OutputLayout {
        self.layouts
            .entry(output)
            .or_insert_with(|| OutputLayout::new(self.split_ratio, self.inner_gap))
    }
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
