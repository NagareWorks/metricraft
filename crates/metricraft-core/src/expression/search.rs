//! Iterative occurrence traversal with a shared work budget.
use super::{Expr, Result};

/// Exact predicates. Omitted fields match every value.
#[derive(Debug, Default, Clone, Copy)]
pub struct Filter<'a> {
    pub kind: Option<&'a str>,
    pub value_type: Option<&'a str>,
    pub name: Option<&'a str>,
}

impl Filter<'_> {
    fn matches(&self, node: &Expr) -> bool {
        self.kind.is_none_or(|s| s == node.node_kind())
            && self.value_type.is_none_or(|s| s == node.value_type())
            && self.name.is_none_or(|s| node.node_name() == Some(s))
    }
}

/// Select every occurrence, stop after one hit, or omit descendants of matches.
#[derive(Debug, Clone, Copy)]
pub enum Search {
    Find,
    First,
    Outermost,
}

impl Expr {
    /// Return paths in preorder, relative to the original root. Charge both
    /// visited edges and copied paths, including repeated shared occurrences.
    pub fn search(
        &self,
        filter: Filter<'_>,
        within: &[usize],
        op: Search,
        max_work: usize,
        max_matches: usize,
    ) -> Result<Vec<Vec<usize>>> {
        let mut remaining = max_work;
        let mut charge = |n| {
            remaining = remaining.checked_sub(n).ok_or("Search exceeds maxWork")?;
            Ok::<_, String>(())
        };
        charge(within.len() + 1)?;
        let root = self.at_path(within)?;
        let mut path = within.to_vec();
        let mut matches = Vec::new();
        // Only copy paths on a hit. Pending siblings borrow from the root.
        let mut stack = vec![(&root, path.len(), 0)];
        while let Some((node, depth, slot)) = stack.pop() {
            if depth > 1024 {
                return Err("Search path exceeds 1024 steps".into());
            }
            if depth > within.len() {
                path.truncate(depth - 1);
                path.push(slot);
            }
            if filter.matches(node) {
                charge(1 + path.len())?;
                if matches.len() >= max_matches {
                    return Err("Too many matches".into());
                }
                matches.push(path.clone());
                match op {
                    Search::First => break,
                    Search::Outermost => continue, // Do not overlap a matched ancestor.
                    Search::Find => {}
                }
            }
            let children = node.child_refs();
            charge(children.len())?;
            stack.extend(children.enumerate().rev().map(|(i, c)| (c, depth + 1, i)));
        }
        Ok(matches)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn shared_occurrences_and_scopes() {
        let leaf = Expr::apply("metric", "up", "", &[]).unwrap();
        let sum = Expr::apply("+", "", "", &[leaf.clone(), leaf]).unwrap();
        let root = Expr::apply("+", "", "", &[sum.clone(), sum]).unwrap();
        let filter = Filter {
            name: Some("up"),
            ..Default::default()
        };
        assert_eq!(
            root.search(filter, &[1], Search::Find, 100, 2).unwrap(),
            vec![vec![1, 0], vec![1, 1]]
        );
        assert_eq!(
            root.search(filter, &[], Search::First, 100, 1).unwrap(),
            vec![vec![0, 0]]
        );
        assert_eq!(
            root.search(Filter::default(), &[], Search::Outermost, 2, 1)
                .unwrap(),
            vec![Vec::<usize>::new()]
        );
        assert!(root.search(filter, &[], Search::Find, 3, 100).is_err());
        assert!(root.search(filter, &[], Search::Find, 100, 3).is_err());
        assert!(root.search(filter, &[2], Search::First, 100, 10).is_err());
    }
}
