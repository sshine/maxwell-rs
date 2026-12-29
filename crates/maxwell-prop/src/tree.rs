//! Lazy rose trees used for integrated shrinking.
//!
//! A [`Tree<T>`] is a root value together with lazily computed children. The
//! children thunk is evaluated at most once and the result is cached; clones of
//! a tree are cheap `Rc` clones and never require `T: Clone`.
//!
//! The tree operations implement Hedgehog's shrinking semantics:
//!
//! * [`Tree::filter`] prunes branches whose root does not satisfy the predicate.
//! * [`Tree::bind`] produces the children of the continuation applied to the
//!   root, followed by the children of the outer tree with the continuation
//!   applied to each. That means an outer value can be shrunk and the
//!   dependent computation is re-run for the shrunk value.

use std::cell::{OnceCell, RefCell};
use std::fmt;
use std::rc::Rc;

/// A lazy rose tree: a root value and zero or more child trees.
pub struct Tree<T> {
    inner: Rc<TreeInner<T>>,
}

struct TreeInner<T> {
    root: Rc<T>,
    children: OnceCell<Vec<Tree<T>>>,
    thunk: RefCell<Option<Box<dyn FnOnce() -> Vec<Tree<T>>>>>,
}

impl<T> Clone for Tree<T> {
    fn clone(&self) -> Self {
        Tree {
            inner: Rc::clone(&self.inner),
        }
    }
}

impl<T: 'static> Tree<T> {
    /// A tree containing a single value and no children.
    pub fn singleton(value: T) -> Tree<T> {
        Tree::from_root_and_lazy(Rc::new(value), Vec::new)
    }

    /// A tree with a root and already-computed children.
    pub fn new(root: T, children: Vec<Tree<T>>) -> Tree<T> {
        Tree::from_root_and_lazy(Rc::new(root), move || children)
    }

    /// A tree whose children are computed on first access.
    pub fn lazy<F>(root: T, children: F) -> Tree<T>
    where
        F: FnOnce() -> Vec<Tree<T>> + 'static,
    {
        Tree::from_root_and_lazy(Rc::new(root), children)
    }

    /// A lazy tree built by unfolding a root value.
    pub fn unfold<F>(root: T, children: F) -> Tree<T>
    where
        F: FnOnce(&T) -> Vec<Tree<T>> + 'static,
    {
        let root = Rc::new(root);
        let root_for_children = Rc::clone(&root);
        Tree::from_root_and_lazy(root, move || children(&root_for_children))
    }

    /// Builds a tree from a shared root handle. Internal building block for
    /// operations that keep the same root but change the children.
    pub(crate) fn from_root_and_lazy<F>(root: Rc<T>, children: F) -> Tree<T>
    where
        F: FnOnce() -> Vec<Tree<T>> + 'static,
    {
        let tree = Tree {
            inner: Rc::new(TreeInner {
                root,
                children: OnceCell::new(),
                thunk: RefCell::new(Some(Box::new(children))),
            }),
        };
        tree
    }

    /// The root value.
    pub fn root(&self) -> &T {
        &self.inner.root
    }

    pub(crate) fn root_rc(&self) -> Rc<T> {
        Rc::clone(&self.inner.root)
    }

    /// The child trees. The children are computed on first call and cached.
    pub fn children(&self) -> &[Tree<T>] {
        self.inner.children.get_or_init(|| {
            let thunk = self.inner.thunk.borrow_mut().take();
            match thunk {
                Some(children) => children(),
                None => Vec::new(),
            }
        })
    }

    /// Returns true if this tree has no children. This forces the children
    /// thunk, so callers should generally prefer [`Tree::root`] when they only
    /// need the value.
    pub fn is_leaf(&self) -> bool {
        self.children().is_empty()
    }

    /// Maps every node of the tree with `f`, lazily.
    pub fn map<U: 'static, F>(self, f: F) -> Tree<U>
    where
        F: Fn(&T) -> U + 'static,
    {
        self.map_rc(Rc::new(f))
    }

    fn map_rc<U: 'static>(self, f: Rc<dyn Fn(&T) -> U>) -> Tree<U> {
        let root = f(self.root());
        let tree = self;
        let f_for_children = Rc::clone(&f);
        Tree::from_root_and_lazy(Rc::new(root), move || {
            tree.children()
                .iter()
                .map(|child| child.clone().map_rc(Rc::clone(&f_for_children)))
                .collect()
        })
    }

    /// Removes all shrinking information, keeping only the root value.
    pub fn prune(self) -> Tree<T> {
        Tree::from_root_and_lazy(self.root_rc(), Vec::new)
    }

    /// Keeps the tree only if the root satisfies `predicate`, pruning every
    /// child branch whose root fails the predicate. A failing root yields
    /// `None`.
    pub fn filter<F>(self, predicate: F) -> Option<Tree<T>>
    where
        F: Fn(&T) -> bool + 'static,
    {
        filter_rc(self, Rc::new(predicate))
    }

    /// Maps and filters in one pass, pruning branches whose mapped value is
    /// `None`. A root mapping to `None` yields `None`.
    pub fn filter_map<U: 'static, F>(self, f: F) -> Option<Tree<U>>
    where
        F: Fn(&T) -> Option<U> + 'static,
    {
        filter_map_rc(self, Rc::new(f))
    }

    /// Monadic bind with Hedgehog's tree semantics.
    ///
    /// The children are the children of `f` applied to the outer root,
    /// interleaved with the children of the outer tree with `f` re-applied.
    /// Outer shrinks come first so that a checker preferring earlier children
    /// shrinks the outer value before the inner value.
    pub fn bind<U: 'static, F>(self, f: F) -> Tree<U>
    where
        F: Fn(&T) -> Tree<U> + 'static,
    {
        bind_rc(self, Rc::new(f))
    }

    /// Flattens a tree of trees.
    pub fn join<U: 'static>(self) -> Tree<U>
    where
        T: Clone + Into<Tree<U>>,
    {
        self.bind(|inner| inner.clone().into())
    }

    /// Prepends additional children to this tree lazily.
    pub fn prepend_children(self, extra: Vec<Tree<T>>) -> Tree<T> {
        let root = self.root_rc();
        let tree = self;
        Tree::from_root_and_lazy(root, move || {
            let mut children = extra;
            children.extend(tree.children().iter().cloned());
            children
        })
    }

    /// Appends additional children to this tree lazily.
    pub fn append_children(self, extra: Vec<Tree<T>>) -> Tree<T> {
        let root = self.root_rc();
        let tree = self;
        Tree::from_root_and_lazy(root, move || {
            let mut children: Vec<Tree<T>> = tree.children().to_vec();
            children.extend(extra);
            children
        })
    }
}

fn filter_rc<T: 'static>(
    tree: Tree<T>,
    predicate: Rc<dyn Fn(&T) -> bool>,
) -> Option<Tree<T>> {
    if !predicate(tree.root()) {
        return None;
    }
    let root = tree.root_rc();
    let predicate_for_children = Rc::clone(&predicate);
    Some(Tree::from_root_and_lazy(root, move || {
        tree.children()
            .iter()
            .filter_map(|child| filter_rc(child.clone(), Rc::clone(&predicate_for_children)))
            .collect()
    }))
}

fn filter_map_rc<T: 'static, U: 'static>(
    tree: Tree<T>,
    f: Rc<dyn Fn(&T) -> Option<U>>,
) -> Option<Tree<U>> {
    let root = f(tree.root())?;
    let f_for_children = Rc::clone(&f);
    Some(Tree::from_root_and_lazy(Rc::new(root), move || {
        tree.children()
            .iter()
            .filter_map(|child| filter_map_rc(child.clone(), Rc::clone(&f_for_children)))
            .collect()
    }))
}

fn bind_rc<T: 'static, U: 'static>(tree: Tree<T>, f: Rc<dyn Fn(&T) -> Tree<U>>) -> Tree<U> {
    let inner = f(tree.root());
    let root = inner.root_rc();
    let f_for_children = Rc::clone(&f);
    let inner_for_children = inner;
    Tree::from_root_and_lazy(root, move || {
        let mut children: Vec<Tree<U>> = tree
            .children()
            .iter()
            .map(|child| bind_rc(child.clone(), Rc::clone(&f_for_children)))
            .collect();
        children.extend(inner_for_children.children().iter().cloned());
        children
    })
}

impl<T: fmt::Debug + 'static> Tree<T> {
    /// Renders the tree as indented text up to a default depth.
    pub fn render(&self) -> String {
        self.render_with_depth(4)
    }

    /// Renders the tree as indented text, limiting recursion depth.
    ///
    /// At the depth limit children are not evaluated, which keeps rendering
    /// finite even for very large lazy trees.
    pub fn render_with_depth(&self, max_depth: usize) -> String {
        let mut out = String::new();
        self.render_into(&mut out, 0, max_depth, 0, "");
        out
    }

    fn render_into(
        &self,
        out: &mut String,
        depth: usize,
        max_depth: usize,
        indent: usize,
        prefix: &str,
    ) {
        use std::fmt::Write;
        let _ = writeln!(out, "{}{}{:?}", "  ".repeat(indent), prefix, self.root());
        if depth >= max_depth {
            let _ = writeln!(out, "{}  ...", "  ".repeat(indent));
            return;
        }
        for (i, child) in self.children().iter().enumerate() {
            child.render_into(out, depth + 1, max_depth, indent + 1, &format!("[{i}] "));
        }
    }
}

impl<T: fmt::Debug + 'static> fmt::Debug for Tree<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

impl<T: fmt::Debug + 'static> fmt::Display for Tree<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.render())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nodes(tree: &Tree<i32>) -> Vec<i32> {
        let mut out = vec![*tree.root()];
        for child in tree.children() {
            out.extend(nodes(child));
        }
        out
    }

    #[test]
    fn singleton_has_no_children() {
        let t = Tree::singleton(3);
        assert_eq!(*t.root(), 3);
        assert!(t.children().is_empty());
        assert_eq!(t.render(), "3\n");
    }

    #[test]
    fn children_are_lazy_and_cached() {
        use std::cell::Cell;
        let calls = Rc::new(Cell::new(0));
        let calls2 = Rc::clone(&calls);
        let t = Tree::lazy(1, move || {
            calls2.set(calls2.get() + 1);
            vec![Tree::singleton(2)]
        });
        assert_eq!(calls.get(), 0);
        assert_eq!(t.children().len(), 1);
        assert_eq!(calls.get(), 1);
        assert_eq!(t.children().len(), 1);
        assert_eq!(calls.get(), 1);
    }

    #[test]
    fn map_is_lazy_and_preserves_shape() {
        let t = Tree::new(
            1,
            vec![
                Tree::new(2, vec![Tree::singleton(4)]),
                Tree::singleton(3),
            ],
        );
        let mapped = t.map(|x| x * 10);
        assert_eq!(*mapped.root(), 10);
        assert_eq!(nodes(&mapped), vec![10, 20, 40, 30]);
    }

    #[test]
    fn filter_prunes_failing_branches() {
        let t = Tree::new(
            0,
            vec![
                Tree::new(2, vec![Tree::singleton(4), Tree::singleton(3)]),
                Tree::new(1, vec![Tree::singleton(6)]),
            ],
        );
        let even = t.clone().filter(|x| x % 2 == 0).unwrap();
        assert_eq!(nodes(&even), vec![0, 2, 4]);
        assert!(t.filter(|x| *x < 0).is_none());
    }

    #[test]
    fn filter_map_prunes_and_transforms() {
        let t = Tree::new(
            1,
            vec![Tree::singleton(2), Tree::singleton(3), Tree::singleton(4)],
        );
        let r = t.filter_map(|x| if x % 2 == 0 { Some(x * 10) } else { None });
        // Root 1 is odd, so the whole tree is pruned.
        assert!(r.is_none());
        let t = Tree::new(2, vec![Tree::singleton(3), Tree::singleton(4)]);
        let r = t.filter_map(|x| if x % 2 == 0 { Some(x * 10) } else { None }).unwrap();
        assert_eq!(nodes(&r), vec![20, 40]);
    }

    #[test]
    fn bind_combines_outer_and_inner_children() {
        // Outer 10 shrinks to 5. Inner depends on outer: value = outer + 1,
        // shrinking inner adds its own child -1.
        let outer = Tree::new(10, vec![Tree::singleton(5)]);
        let bound = outer.bind(|x| {
            let x = *x;
            Tree::new(x + 1, vec![Tree::singleton(x), Tree::singleton(x + 10)])
        });
        assert_eq!(*bound.root(), 11);
        // Children: outer shrink re-bound (5 -> root 6, children 5, 15 + inner),
        // then inner children of the original root (10, 20).
        let children = bound.children();
        assert_eq!(*children[0].root(), 6);
        assert_eq!(*children[0].children()[0].root(), 5);
        assert_eq!(*children[1].root(), 10);
        assert_eq!(*children[2].root(), 20);
        assert_eq!(children[0].children().len(), 2);
    }

    #[test]
    fn join_flattens() {
        let inner = Tree::new(2, vec![Tree::singleton(1)]);
        let outer = Tree::new(inner, vec![Tree::singleton(Tree::singleton(9))]);
        let flat = outer.join();
        assert_eq!(*flat.root(), 2);
        let child_roots: Vec<_> = flat.children().iter().map(|c| *c.root()).collect();
        assert_eq!(child_roots, vec![9, 1]);
    }

    #[test]
    fn prune_removes_children_without_cloning_value() {
        struct NoClone(i32);
        let t = Tree::new(NoClone(1), vec![Tree::singleton(NoClone(0))]);
        let p = t.prune();
        assert_eq!(p.root().0, 1);
        assert!(p.children().is_empty());
    }

    #[test]
    fn prepend_and_append_children() {
        let t = Tree::new(5, vec![Tree::singleton(4)]);
        let t = t.prepend_children(vec![Tree::singleton(0)]);
        let roots: Vec<_> = t.children().iter().map(|c| *c.root()).collect();
        assert_eq!(roots, vec![0, 4]);
        let t = t.append_children(vec![Tree::singleton(1)]);
        let roots: Vec<_> = t.children().iter().map(|c| *c.root()).collect();
        assert_eq!(roots, vec![0, 4, 1]);
    }

    #[test]
    fn render_shows_tree_structure_and_limits_depth() {
        let t = Tree::new(1, vec![Tree::new(2, vec![Tree::singleton(3)])]);
        let s = t.render_with_depth(1);
        assert!(s.contains("1"));
        assert!(s.contains("[0] 2"));
        assert!(s.contains("..."));
        assert!(!s.contains("3"));
        assert!(t.render().contains("[0] 3"));
    }
}
