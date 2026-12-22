//! An identifier in a .ras file is a request, never a grant. Only the
//! trusted host supplies the grant set. No Raspel value represents a handle.
use super::{
    parser_mode,
    policy::{self, Policy},
    Program, Result,
};
use std::collections::BTreeSet;

pub struct Grants(BTreeSet<String>);

impl Grants {
    pub fn from_args(mut args: &[String]) -> Result<Self> {
        let mut names = BTreeSet::new();
        while let [flag, name, rest @ ..] = args {
            if flag != "--grant" || !names.insert(name.clone()) {
                return Err("expected distinct --grant NAME arguments".into());
            }
            args = rest;
        }
        if !args.is_empty() {
            return Err("expected --grant NAME".into());
        }
        Ok(Self(names))
    }

    // A program may use a grant repeatedly. Both the history and the
    // capability budget are checked over the complete sequence of uses.
    pub fn bind(
        &self,
        rules: &str,
        source: &str,
        revoked: &BTreeSet<String>,
        arithmetic: bool,
    ) -> Result<Option<BoundProgram>> {
        let (mut graph, mut policy) = policy::parse_mode(rules, arithmetic)?;
        policy.link(&mut graph, parser_mode(source, arithmetic)?.program()?)?;
        let required: BTreeSet<_> = graph
            .releases
            .iter()
            .filter_map(|r| r.via.clone())
            .collect();
        if required != self.0 || uses_revoked(&policy, revoked) {
            return Ok(None);
        }
        Ok(Some(BoundProgram { graph, policy }))
    }
}

// Construction stays private. The monitor consumes the binding once, under
// the publication lock, after checking the independent symbolic proof.
pub struct BoundProgram {
    graph: Program,
    policy: Policy,
}

impl BoundProgram {
    pub fn graph(&self) -> &Program {
        &self.graph
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn into_parts(self) -> (Program, Policy) {
        (self.graph, self.policy)
    }
}

// Linking projects every potential slot to the selected capability and
// all its ancestors. Check the full chain regardless of actual inputs.
pub fn uses_revoked(policy: &Policy, revoked: &BTreeSet<String>) -> bool {
    policy.scopes.iter().any(|scope| {
        scope.target.is_some() && !scope.trace.is_empty() && revoked.contains(&scope.name)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const RULES: &str = "observer a budget 1; observer b budget 1;
        capability family to a budget 1;
        capability sub from family budget 1;
        capability leaf from sub budget 1;";

    #[test]
    fn names_do_not_grant_authority() {
        let empty = Grants::from_args(&[]).unwrap();
        let src = "let leaf = true; reveal leaf to a via leaf when false;";
        assert!(empty
            .bind(RULES, src, &BTreeSet::new(), true)
            .unwrap()
            .is_none());
        let args = ["--grant".into(), "leaf".into()];
        let grants = Grants::from_args(&args).unwrap();
        assert!(grants
            .bind(RULES, src, &BTreeSet::new(), true)
            .unwrap()
            .is_some());
        for name in ["family", "sub", "leaf"] {
            let revoked = BTreeSet::from([name.into()]);
            assert!(grants.bind(RULES, src, &revoked, true).unwrap().is_none());
        }
        assert!(Grants::from_args(&[args.clone(), args].concat()).is_err());
    }

    #[test]
    fn no_alternate_recipient_or_legacy_route() {
        let grants = Grants::from_args(&["--grant".into(), "leaf".into()]).unwrap();
        for src in [
            "reveal true to a;",
            "reveal true to b via leaf;",
            "reveal false to leaf via leaf;",
            "request false by b via leaf when true;",
            "reveal true to a via a;",
            "reveal true to a via missing;",
            "reveal true to a via leaf; reveal true to a;",
            "reveal true to a via \"leaf\";",
            "capability forged to a budget 1; reveal false to a via forged;",
        ] {
            assert!(
                grants.bind(RULES, src, &BTreeSet::new(), true).is_err(),
                "{src}"
            );
        }
    }

    #[test]
    fn lineage_is_fixed_by_the_trusted_policy() {
        for extra in [
            "capability bad from a budget 1;",
            "capability bad from bad budget 1;",
            "capability bad from missing budget 1;",
            "capability bad from leaf to b budget 1;",
            "capability bad to leaf budget 1;",
            "coalition invalid a leaf budget 1;",
            "coalition pair a b budget 1; capability bad to pair budget 1;",
            "capability a to b budget 1;",
            "knows leaf true;",
        ] {
            assert!(
                policy::parse(&format!("{RULES} {extra}")).is_err(),
                "{extra}"
            );
        }
    }
}
