//! Ordering of the member list. Pure functions.

use std::cmp::Ordering;

use overlan_ipc::Member;

/// Members ordered for display: online ones first, then alphabetically
/// (case-insensitive), with the member id as a stable tie-breaker.
pub(crate) fn sorted(members: &[Member]) -> Vec<&Member> {
    let mut sorted: Vec<&Member> = members.iter().collect();
    sorted.sort_by(|a, b| compare(a, b));
    sorted
}

fn compare(a: &Member, b: &Member) -> Ordering {
    b.online
        .cmp(&a.online)
        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
        .then_with(|| a.node_id.cmp(&b.node_id))
}

#[cfg(test)]
mod tests {
    use std::net::Ipv4Addr;

    use overlan_ipc::{Quality, Role};

    use super::*;

    fn member(node_id: u32, name: &str, online: bool) -> Member {
        Member {
            node_id,
            name: name.into(),
            address: Ipv4Addr::new(10, 88, 0, 2),
            role: Role::Member,
            online,
            last_seen: 0,
            hosting: None,
            path: None,
            quality: Quality::default(),
            server_rtt_ms: None,
            paths: Vec::new(),
            route: None,
            direct: overlan_ipc::DirectState::Unavailable,
            nat_strict: None,
            racing: false,
            up_to_date: None,
            version: None,
            note: None,
        }
    }

    fn names(members: &[Member]) -> Vec<&str> {
        sorted(members).into_iter().map(|m| m.name.as_str()).collect()
    }

    #[test]
    fn online_members_come_first() {
        let members = [
            member(1, "Ana", false),
            member(2, "Zoe", true),
            member(3, "Bea", true),
        ];
        assert_eq!(names(&members), ["Bea", "Zoe", "Ana"]);
    }

    #[test]
    fn names_sort_case_insensitively() {
        let members = [
            member(1, "carla", true),
            member(2, "Bruno", true),
            member(3, "Ana", true),
        ];
        assert_eq!(names(&members), ["Ana", "Bruno", "carla"]);
    }

    #[test]
    fn equal_names_fall_back_to_the_member_id() {
        let members = [member(9, "Sam", true), member(4, "sam", true)];
        let order: Vec<u32> = sorted(&members).iter().map(|m| m.node_id).collect();
        assert_eq!(order, [4, 9]);
    }

    #[test]
    fn empty_list_is_fine() {
        assert_eq!(sorted(&[]).len(), 0);
    }
}
