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

enum LayoutNode<K> {
    Leaf(K),
    Split {
        horizontal: bool,
        left: Box<LayoutNode<K>>,
        right: Box<LayoutNode<K>>,
    },
}

/// Persistent topology whose leaves own stable keys. Window order in another
/// container never determines which leaf is removed or receives geometry.
pub struct LayoutTree<K = usize> {
    root: Option<Box<LayoutNode<K>>>,
    split_ratio: f64,
    inner_gap: f64,
    len: usize,
    next_key: usize,
}

impl<K: Clone + Eq> LayoutTree<K> {
    pub fn new(split_ratio: f64, inner_gap: f64) -> Self {
        Self {
            root: None,
            split_ratio: valid_ratio(split_ratio),
            inner_gap: inner_gap.max(0.0),
            len: 0,
            next_key: 0,
        }
    }
    pub fn len(&self) -> usize {
        self.len
    }
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
    pub fn split_ratio(&self) -> f64 {
        self.split_ratio
    }
    pub fn set_split_ratio(&mut self, ratio: f64) {
        self.split_ratio = valid_ratio(ratio);
    }
    pub fn contains(&self, key: &K) -> bool {
        self.keys().iter().any(|k| k == key)
    }
    pub fn keys(&self) -> Vec<K> {
        fn visit<K: Clone>(node: &LayoutNode<K>, out: &mut Vec<K>) {
            match node {
                LayoutNode::Leaf(key) => out.push(key.clone()),
                LayoutNode::Split { left, right, .. } => {
                    visit(left, out);
                    visit(right, out);
                }
            }
        }
        let mut out = Vec::with_capacity(self.len);
        if let Some(root) = &self.root {
            visit(root, &mut out);
        }
        out
    }
    pub fn insert_key(&mut self, key: K) -> bool {
        if self.contains(&key) {
            return false;
        }
        let horizontal = self.len % 2 == 1;
        self.root = Some(match self.root.take() {
            None => Box::new(LayoutNode::Leaf(key)),
            Some(root) => split_deepest_right(root, horizontal, key),
        });
        self.len += 1;
        true
    }
    pub fn remove_key(&mut self, key: &K) -> bool {
        let mut removed = false;
        if let Some(root) = self.root.take() {
            self.root = remove_node(root, key, &mut removed);
        }
        if removed {
            self.len -= 1;
        }
        removed
    }
    pub fn swap_keys(&mut self, a: &K, b: &K) -> bool {
        if a == b || !self.contains(a) || !self.contains(b) {
            return false;
        }
        fn visit<K: Clone + Eq>(node: &mut LayoutNode<K>, a: &K, b: &K) {
            match node {
                LayoutNode::Leaf(key) => {
                    if key == a {
                        *key = b.clone();
                    } else if key == b {
                        *key = a.clone();
                    }
                }
                LayoutNode::Split { left, right, .. } => {
                    visit(left, a, b);
                    visit(right, a, b);
                }
            }
        }
        if let Some(root) = &mut self.root {
            visit(root, a, b);
        }
        true
    }
    pub fn arrange_keyed(&self, area: WindowGeometry) -> Vec<(K, WindowGeometry)> {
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
    pub fn arrange(&self, area: WindowGeometry) -> Vec<WindowGeometry> {
        self.arrange_keyed(area)
            .into_iter()
            .map(|(_, geo)| geo)
            .collect()
    }
}

// Count-only convenience for independent algorithm probes. The compositor uses
// insert_key/remove_key exclusively and never addresses leaves by position.
impl LayoutTree<usize> {
    pub fn insert(&mut self) {
        let key = self.next_key;
        self.next_key += 1;
        self.insert_key(key);
    }
    pub fn remove(&mut self, index: usize) {
        if let Some(key) = self.keys().get(index).copied() {
            self.remove_key(&key);
        }
    }
}

fn split_deepest_right<K>(
    node: Box<LayoutNode<K>>,
    horizontal: bool,
    key: K,
) -> Box<LayoutNode<K>> {
    match *node {
        LayoutNode::Leaf(old) => Box::new(LayoutNode::Split {
            horizontal,
            left: Box::new(LayoutNode::Leaf(old)),
            right: Box::new(LayoutNode::Leaf(key)),
        }),
        LayoutNode::Split {
            horizontal: h,
            left,
            right,
        } => Box::new(LayoutNode::Split {
            horizontal: h,
            left,
            right: split_deepest_right(right, horizontal, key),
        }),
    }
}

fn remove_node<K: Eq>(
    node: Box<LayoutNode<K>>,
    key: &K,
    removed: &mut bool,
) -> Option<Box<LayoutNode<K>>> {
    match *node {
        LayoutNode::Leaf(ref value) if value == key => {
            *removed = true;
            None
        }
        LayoutNode::Leaf(_) => Some(node),
        LayoutNode::Split {
            horizontal,
            left,
            right,
        } => {
            let left = remove_node(left, key, removed);
            let right = remove_node(right, key, removed);
            match (left, right) {
                (Some(left), Some(right)) => Some(Box::new(LayoutNode::Split {
                    horizontal,
                    left,
                    right,
                })),
                (left, right) => left.or(right),
            }
        }
    }
}

fn arrange_node<K: Clone>(
    node: &LayoutNode<K>,
    area: WindowGeometry,
    gap: f64,
    ratio: f64,
    out: &mut Vec<(K, WindowGeometry)>,
) {
    match node {
        LayoutNode::Leaf(key) => out.push((key.clone(), normalize_area(area))),
        LayoutNode::Split {
            horizontal,
            left,
            right,
        } => {
            let (a, b) = split_area(area, *horizontal, gap, ratio);
            arrange_node(left, a, gap, ratio, out);
            arrange_node(right, b, gap, ratio, out);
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
