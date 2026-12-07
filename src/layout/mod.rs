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

#[derive(Clone)]
enum LayoutNode<K> {
    Leaf(K),
    Split {
        horizontal: bool,
        ratio: f64,
        left: Box<LayoutNode<K>>,
        right: Box<LayoutNode<K>>,
    },
}

/// Persistent topology whose leaves own stable keys. Window order in another
/// container never determines which leaf is removed or receives geometry.
#[derive(Clone)]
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
        fn reset<K>(node: &mut LayoutNode<K>, ratio: f64) {
            if let LayoutNode::Split {
                ratio: value,
                left,
                right,
                ..
            } = node
            {
                *value = ratio;
                reset(left, ratio);
                reset(right, ratio);
            }
        }
        if let Some(root) = &mut self.root {
            reset(root, self.split_ratio);
        }
    }
    /// Config reload changes future splits without resetting user-resized nodes.
    pub fn set_defaults(&mut self, split_ratio: f64, inner_gap: f64) {
        self.split_ratio = valid_ratio(split_ratio);
        self.inner_gap = inner_gap.max(0.0);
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
            Some(root) => split_deepest_right(root, horizontal, self.split_ratio, key),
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
    /// Combine disjoint persistent subtrees without rebuilding their splits.
    pub fn merge_from(&mut self, mut other: Self) -> bool {
        if other.keys().iter().any(|key| self.contains(key)) {
            return false;
        }
        self.len += other.len;
        self.next_key = self.next_key.max(other.next_key);
        self.root = match (self.root.take(), other.root.take()) {
            (None, root) | (root, None) => root,
            (Some(left), Some(right)) => Some(Box::new(LayoutNode::Split {
                horizontal: true,
                ratio: self.split_ratio,
                left,
                right,
            })),
        };
        true
    }
    /// Change a tree slot's identity while keeping its exact split path.
    pub fn replace_key(&mut self, old: &K, new: K) -> bool {
        if !self.contains(old) || self.contains(&new) {
            return false;
        }
        fn replace<K: Clone + Eq>(node: &mut LayoutNode<K>, old: &K, new: &K) {
            match node {
                LayoutNode::Leaf(key) => {
                    if key == old {
                        *key = new.clone();
                    }
                }
                LayoutNode::Split { left, right, .. } => {
                    replace(left, old, new);
                    replace(right, old, new);
                }
            }
        }
        if let Some(root) = &mut self.root {
            replace(root, old, &new);
        }
        true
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
            arrange_node(root, normalize_area(area), self.inner_gap, &mut out);
        }
        out
    }
    /// Resize the deepest split on this leaf's path with the requested axis.
    /// Positive delta always grows the focused child, including right/bottom.
    pub fn resize_key(
        &mut self,
        key: &K,
        horizontal: bool,
        delta: f64,
        area: WindowGeometry,
        minimum: impl Fn(&K) -> (f64, f64),
    ) -> bool {
        fn contains<K: Eq>(node: &LayoutNode<K>, key: &K) -> bool {
            match node {
                LayoutNode::Leaf(k) => k == key,
                LayoutNode::Split { left, right, .. } => {
                    contains(left, key) || contains(right, key)
                }
            }
        }
        fn min_size<K>(
            node: &LayoutNode<K>,
            gap: f64,
            minimum: &impl Fn(&K) -> (f64, f64),
        ) -> (f64, f64) {
            match node {
                LayoutNode::Leaf(k) => minimum(k),
                LayoutNode::Split {
                    horizontal,
                    left,
                    right,
                    ..
                } => {
                    let a = min_size(left, gap, minimum);
                    let b = min_size(right, gap, minimum);
                    if *horizontal {
                        (a.0 + b.0 + gap, a.1.max(b.1))
                    } else {
                        (a.0.max(b.0), a.1 + b.1 + gap)
                    }
                }
            }
        }
        fn resize<K: Eq>(
            node: &mut LayoutNode<K>,
            key: &K,
            axis: bool,
            delta: f64,
            area: WindowGeometry,
            gap: f64,
            minimum: &impl Fn(&K) -> (f64, f64),
        ) -> Option<bool> {
            let LayoutNode::Split {
                horizontal,
                ratio,
                left,
                right,
            } = node
            else {
                return None;
            };
            let in_left = contains(left, key);
            if !in_left && !contains(right, key) {
                return None;
            }
            let (a, b) = split_area(area, *horizontal, gap, *ratio);
            let deeper = if in_left {
                resize(left, key, axis, delta, a, gap, minimum)
            } else {
                resize(right, key, axis, delta, b, gap, minimum)
            };
            if deeper.is_some() {
                return deeper;
            }
            if *horizontal != axis {
                return None;
            }
            let extent = if axis { area.width } else { area.height };
            let gap = gap.round().min((extent - 2.0).max(0.0));
            let first = if axis { a.width } else { a.height };
            let min_a = min_size(left, gap, minimum);
            let min_b = min_size(right, gap, minimum);
            let lo = (if axis { min_a.0 } else { min_a.1 })
                .max(extent * 0.1 - gap / 2.0)
                .ceil();
            let hi = (extent - gap - if axis { min_b.0 } else { min_b.1 })
                .min(extent * 0.9 - gap / 2.0)
                .floor();
            if lo > hi || extent <= 1.0 {
                return Some(false);
            }
            let wanted = (first + if in_left { delta } else { -delta })
                .round()
                .clamp(lo, hi);
            let changed = (wanted - first).abs() >= 1.0;
            if changed {
                *ratio = (wanted + gap / 2.0) / extent;
            }
            Some(changed)
        }
        if !delta.is_finite() {
            return false;
        }
        self.root.as_mut().is_some_and(|root| {
            resize(
                root,
                key,
                horizontal,
                delta,
                normalize_area(area),
                self.inner_gap,
                &minimum,
            )
            .unwrap_or(false)
        })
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
    initial_ratio: f64,
    key: K,
) -> Box<LayoutNode<K>> {
    match *node {
        LayoutNode::Leaf(old) => Box::new(LayoutNode::Split {
            horizontal,
            ratio: initial_ratio,
            left: Box::new(LayoutNode::Leaf(old)),
            right: Box::new(LayoutNode::Leaf(key)),
        }),
        LayoutNode::Split {
            horizontal: h,
            ratio,
            left,
            right,
        } => Box::new(LayoutNode::Split {
            horizontal: h,
            ratio,
            left,
            right: split_deepest_right(right, horizontal, initial_ratio, key),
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
            ratio,
            left,
            right,
        } => {
            let left = remove_node(left, key, removed);
            let right = remove_node(right, key, removed);
            match (left, right) {
                (Some(left), Some(right)) => Some(Box::new(LayoutNode::Split {
                    horizontal,
                    ratio,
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
    out: &mut Vec<(K, WindowGeometry)>,
) {
    match node {
        LayoutNode::Leaf(key) => out.push((key.clone(), normalize_area(area))),
        LayoutNode::Split {
            horizontal,
            ratio,
            left,
            right,
        } => {
            let (a, b) = split_area(area, *horizontal, gap, *ratio);
            arrange_node(left, a, gap, out);
            arrange_node(right, b, gap, out);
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

/// Spatial commands use geometry rather than insertion order. Prefer candidates
/// whose perpendicular spans overlap, then the closest edge and centre.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}
impl Direction {
    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "left" => Some(Self::Left),
            "right" => Some(Self::Right),
            "up" => Some(Self::Up),
            "down" => Some(Self::Down),
            _ => None,
        }
    }
    pub fn delta(self, step: f64) -> (f64, f64) {
        match self {
            Self::Left => (-step, 0.0),
            Self::Right => (step, 0.0),
            Self::Up => (0.0, -step),
            Self::Down => (0.0, step),
        }
    }
}
pub fn directional_neighbor<K: Clone + Eq>(
    items: &[(K, WindowGeometry)],
    key: &K,
    direction: Direction,
) -> Option<K> {
    let origin = items.iter().find(|(k, _)| k == key)?.1;
    let horizontal = matches!(direction, Direction::Left | Direction::Right);
    let axes = |g: WindowGeometry| {
        if horizontal {
            (g.x, g.width, g.y, g.height)
        } else {
            (g.y, g.height, g.x, g.width)
        }
    };
    let (p, e, q, f) = axes(origin);
    let sign = if matches!(direction, Direction::Left | Direction::Up) {
        -1.0
    } else {
        1.0
    };
    items
        .iter()
        .filter(|(k, _)| k != key)
        .filter_map(|(k, g)| {
            let (a, b, c, d) = axes(*g);
            let distance = sign * (a + b / 2.0 - p - e / 2.0);
            if distance <= 0.5 {
                return None;
            }
            let overlap = (q + f).min(c + d) - q.max(c);
            let edge = if sign > 0.0 {
                (a - p - e).max(0.0)
            } else {
                (p - a - b).max(0.0)
            };
            Some((
                k,
                (
                    overlap <= 0.0,
                    edge,
                    (c + d / 2.0 - q - f / 2.0).abs(),
                    distance,
                ),
            ))
        })
        .min_by(|a, b| a.1.partial_cmp(&b.1).unwrap())
        .map(|(k, _)| k.clone())
}
