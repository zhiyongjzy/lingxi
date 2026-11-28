//! 灵犀布局引擎 — 动态平铺

/// 窗口在布局中的几何信息
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WindowGeometry {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

/// 布局算法 trait
pub trait LayoutEngine {
    /// 给定一组窗口和可用区域，计算每个窗口的位置
    fn arrange(&self, window_count: usize, area: WindowGeometry) -> Vec<WindowGeometry>;
}

/// Dwindle 布局 (Hyprland 默认)
/// 每次对半分割，交替水平/垂直
pub struct DwindleLayout {
    pub split_ratio: f64,
    pub inner_gap: f64,
}

impl Default for DwindleLayout {
    fn default() -> Self {
        Self {
            split_ratio: 0.5,
            inner_gap: 5.0,
        }
    }
}

impl LayoutEngine for DwindleLayout {
    fn arrange(&self, window_count: usize, area: WindowGeometry) -> Vec<WindowGeometry> {
        if window_count == 0 {
            return vec![];
        }
        if window_count == 1 {
            return vec![normalize_area(area)];
        }

        let gap = self.inner_gap;
        let mut result = Vec::with_capacity(window_count);
        let mut remaining = normalize_area(area);
        let mut horizontal = true;

        for i in 0..window_count {
            if i == window_count - 1 {
                // Last window: pixel-align to fill remaining space exactly
                result.push(WindowGeometry {
                    x: remaining.x.round(),
                    y: remaining.y.round(),
                    width: remaining.width.round(),
                    height: remaining.height.round(),
                });
                break;
            }

            let (current, next) = split_area(remaining, horizontal, gap, self.split_ratio);

            result.push(current);
            remaining = next;
            horizontal = !horizontal;
        }

        result
    }
}

// ============================================================================
// 持久化 dwindle 布局树 (架构 A)
// ============================================================================

enum LayoutNode {
    Leaf,
    Split {
        horizontal: bool,
        left: Box<LayoutNode>,
        right: Box<LayoutNode>,
    },
}

pub struct LayoutTree {
    root: Option<Box<LayoutNode>>,
    split_ratio: f64,
    inner_gap: f64,
    len: usize,
}

impl LayoutTree {
    pub fn new(split_ratio: f64, inner_gap: f64) -> Self {
        Self {
            root: None,
            split_ratio: valid_ratio(split_ratio),
            inner_gap: inner_gap.max(0.0),
            len: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn set_split_ratio(&mut self, ratio: f64) {
        self.split_ratio = valid_ratio(ratio);
    }
    pub fn split_ratio(&self) -> f64 {
        self.split_ratio
    }
    pub fn insert(&mut self) {
        let horizontal = self.len % 2 == 1;
        self.len += 1;
        self.root = Some(match self.root.take() {
            None => Box::new(LayoutNode::Leaf),
            Some(root) => split_deepest_right(root, horizontal),
        });
    }
    pub fn remove(&mut self, idx: usize) {
        if let Some(root) = self.root.take() {
            let mut counter = 0usize;
            let mut done = false;
            self.root = remove_node(root, idx, &mut counter, &mut done);
            if done {
                self.len -= 1;
            }
        }
    }
    pub fn arrange(
        &self,
        area: crate::layout::WindowGeometry,
    ) -> Vec<crate::layout::WindowGeometry> {
        let mut out = Vec::with_capacity(self.len);
        if let Some(root) = &self.root {
            arrange_node(
                root,
                normalize_area(area),
                self.inner_gap,
                self.split_ratio,
                &mut out,
            );
        }
        out
    }
}

fn split_deepest_right(node: Box<LayoutNode>, horizontal: bool) -> Box<LayoutNode> {
    match *node {
        LayoutNode::Leaf => Box::new(LayoutNode::Split {
            horizontal,
            left: Box::new(LayoutNode::Leaf),
            right: Box::new(LayoutNode::Leaf),
        }),
        LayoutNode::Split {
            horizontal: h,
            left,
            right,
        } => Box::new(LayoutNode::Split {
            horizontal: h,
            left,
            right: split_deepest_right(right, horizontal),
        }),
    }
}

fn remove_node(
    node: Box<LayoutNode>,
    idx: usize,
    counter: &mut usize,
    done: &mut bool,
) -> Option<Box<LayoutNode>> {
    if *done {
        return Some(node);
    }
    match *node {
        LayoutNode::Leaf => {
            if *counter == idx {
                *done = true;
                return None;
            }
            *counter += 1;
            Some(node)
        }
        LayoutNode::Split {
            horizontal,
            left,
            right,
        } => {
            let new_left = remove_node(left, idx, counter, done);
            if new_left.is_none() {
                return Some(right);
            }
            let new_right = remove_node(right, idx, counter, done);
            if new_right.is_none() {
                return new_left;
            }
            Some(Box::new(LayoutNode::Split {
                horizontal,
                left: new_left.unwrap(),
                right: new_right.unwrap(),
            }))
        }
    }
}

fn arrange_node(
    node: &LayoutNode,
    area: crate::layout::WindowGeometry,
    gap: f64,
    split_ratio: f64,
    out: &mut Vec<crate::layout::WindowGeometry>,
) {
    match node {
        LayoutNode::Leaf => {
            out.push(crate::layout::WindowGeometry {
                x: area.x.round(),
                y: area.y.round(),
                width: area.width.round(),
                height: area.height.round(),
            });
        }
        LayoutNode::Split {
            horizontal,
            left,
            right,
        } => {
            let (left_area, right_area) = split_area(area, *horizontal, gap, split_ratio);
            arrange_node(left, left_area, gap, split_ratio, out);
            arrange_node(right, right_area, gap, split_ratio, out);
        }
    }
}

fn valid_ratio(ratio: f64) -> f64 {
    if ratio.is_finite() {
        ratio.clamp(0.1, 0.9)
    } else {
        0.5
    }
}

fn normalize_area(area: WindowGeometry) -> WindowGeometry {
    WindowGeometry {
        x: area.x.round(),
        y: area.y.round(),
        width: area.width.round().max(1.0),
        height: area.height.round().max(1.0),
    }
}

fn split_area(
    area: WindowGeometry,
    horizontal: bool,
    gap: f64,
    ratio: f64,
) -> (WindowGeometry, WindowGeometry) {
    let extent = if horizontal { area.width } else { area.height };
    // At one pixel there is no disjoint split. Overlap rather than generating
    // negative sizes or placing a client outside the available area.
    if extent < 2.0 {
        return (area, area);
    }
    let gap = gap.round().max(0.0).min(extent - 2.0);
    let first = (extent * valid_ratio(ratio) - gap / 2.0)
        .round()
        .clamp(1.0, extent - gap - 1.0);
    let mut left = area;
    let mut right = area;
    if horizontal {
        left.width = first;
        right.x += first + gap;
        right.width -= first + gap;
    } else {
        left.height = first;
        right.y += first + gap;
        right.height -= first + gap;
    }
    (left, right)
}
