//! A comparison is scalar when both arguments are numbers or both are
//! strings. Addition propagates that choice. Other operators need numbers
//! to produce a scalar. Compile the equalities once, even when a parameter
//! occurs in multiple comparisons, and retain only one rule per parameter.
use super::Type;

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, PartialOrd, Ord)]
pub(super) struct Group(usize);

impl Group {
    pub(super) const NUMBER: Self = Self(0);
    const TEXT: Self = Self(1);

    fn parameter(index: usize) -> Self {
        Self(index + 2)
    }

    pub(super) fn accepts(self, ty: Type, types: &[Type]) -> bool {
        match self {
            Self::NUMBER => ty == Type::Scalar,
            Self::TEXT => ty == Type::String,
            Self(i) => matches!(ty, Type::Scalar | Type::String) && ty == types[i - 2],
        }
    }
}

pub(super) struct Groups {
    parents: Vec<Group>,
    pub(super) vector: bool,
}

impl Groups {
    pub(super) fn new(arity: usize) -> Self {
        Self {
            parents: (0..arity + 2).map(Group).collect(),
            vector: false,
        }
    }

    pub(super) fn comparison(&mut self) -> Group {
        let group = Group(self.parents.len());
        self.parents.push(group);
        group
    }

    fn root(&mut self, mut group: Group) -> Group {
        while group != self.parents[group.0] {
            let parent = self.parents[group.0];
            self.parents[group.0] = self.parents[parent.0];
            group = self.parents[group.0];
        }
        group
    }

    fn link(&mut self, left: Group, right: Group) {
        let a = self.root(left);
        let b = self.root(right);
        // Constants precede parameters, which precede temporary groups.
        // A parameter's representative is always a constant or a parameter.
        if a.min(b) == Group::NUMBER && a.max(b) == Group::TEXT {
            self.vector = true;
        } else {
            self.parents[a.max(b).0] = a.min(b);
        }
    }

    pub(super) fn require(&mut self, group: Group, ty: Type) {
        match ty {
            Type::Scalar => self.link(group, Group::NUMBER),
            Type::String => self.link(group, Group::TEXT),
            _ => self.vector = true,
        }
    }

    pub(super) fn bind(&mut self, group: Group, index: usize) {
        self.link(group, Group::parameter(index))
    }

    pub(super) fn rule(&mut self, index: usize) -> Group {
        self.root(Group::parameter(index))
    }
}
