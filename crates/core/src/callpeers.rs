//! Görüşmede görülen kişiler (arama geçmişi): aynı kişi bir kez yazılır.
//!
//! Bir eşin hesabı (`fid`) ve gerçek adı çoğu zaman bağlantıdan sonra öğrenilir;
//! ada göre tutulan kayıt, hesap gelince ikinci bir satıra dönüşüyordu.

#[derive(Clone, Debug, PartialEq)]
pub struct Person {
    pub fid: Option<String>,
    pub name: String,
}

#[derive(Debug)]
struct Row {
    peer_ids: Vec<String>,
    fid: Option<String>,
    name: String,
}

#[derive(Debug, Default)]
pub struct SeenPeople {
    rows: Vec<Row>,
    /// Aranan / arayan kişi; daha odada görülmeden listeye konur.
    target: Option<String>,
}

const MAX: usize = 12;

impl SeenPeople {
    pub fn set_target(&mut self, fid: &str, name: &str) {
        if fid.is_empty() {
            return;
        }
        self.target = Some(fid.to_string());
        self.rows.push(Row { peer_ids: Vec::new(), fid: Some(fid.into()), name: name.into() });
    }

    /// Odadaki bir eş; her örneklemede yeniden çağrılabilir.
    pub fn see(&mut self, peer_id: &str, fid: Option<&str>, name: &str) {
        let fid = fid.filter(|f| !f.is_empty());
        let by_peer = self.rows.iter().position(|r| r.peer_ids.iter().any(|p| p == peer_id));
        let by_fid = fid.and_then(|f| self.rows.iter().position(|r| r.fid.as_deref() == Some(f)));
        let at = match (by_fid, by_peer) {
            (Some(f), Some(p)) if f != p => {
                self.rows[p].peer_ids.retain(|x| x != peer_id);
                self.rows[f].peer_ids.push(peer_id.into());
                // Hesabı bilinmeyen satır bu kişinin ilk hâliydi.
                if self.rows[p].fid.is_none() && self.rows[p].peer_ids.is_empty() {
                    self.rows.remove(p);
                    if p < f { f - 1 } else { f }
                } else {
                    f
                }
            }
            (Some(f), None) => {
                self.rows[f].peer_ids.push(peer_id.into());
                f
            }
            (Some(f), Some(_)) => f,
            (None, Some(p)) => {
                if let Some(f) = fid {
                    self.rows[p].fid = Some(f.into());
                }
                p
            }
            (None, None) => {
                self.rows.push(Row { peer_ids: vec![peer_id.into()], fid: fid.map(str::to_string), name: String::new() });
                self.rows.len() - 1
            }
        };
        if !name.is_empty() {
            self.rows[at].name = name.into();
        }
    }

    /// Geçmişe yazılacak liste. `direct`: birebir arama; hesabını hiç bildirmeyen
    /// tek eş, aranan kişinin kendisidir.
    pub fn finish(self, me: &str, direct: bool) -> Vec<Person> {
        let target_unseen = direct && self.rows.iter().any(|r| r.fid == self.target && r.fid.is_some() && r.peer_ids.is_empty());
        let unknown = self.rows.iter().filter(|r| r.fid.is_none()).count();
        let mut out: Vec<Person> = Vec::new();
        for r in &self.rows {
            let skip = match &r.fid {
                Some(f) => f == me,
                None => {
                    r.name.is_empty()
                        || (target_unseen && unknown == 1)
                        || self.rows.iter().any(|x| x.fid.is_some() && x.name == r.name)
                        || out.iter().any(|x| x.fid.is_none() && x.name == r.name)
                }
            };
            if !skip {
                out.push(Person { fid: r.fid.clone(), name: r.name.clone() });
            }
        }
        out.truncate(MAX);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(fid: Option<&str>, name: &str) -> Person {
        Person { fid: fid.map(str::to_string), name: name.into() }
    }

    #[test]
    fn account_learned_after_the_name_is_one_person() {
        let mut s = SeenPeople::default();
        s.see("p1", None, "Bilinmeyen Arkadaş");
        s.see("p1", None, "Ali");
        s.see("p1", Some("F1"), "Ali");
        s.see("p1", Some("F1"), "Ali");
        assert_eq!(s.finish("ME", false), vec![p(Some("F1"), "Ali")]);
    }

    #[test]
    fn target_is_merged_with_the_peer_that_joins() {
        let mut s = SeenPeople::default();
        s.set_target("F1", "Ali (kayıtlı)");
        s.see("p1", None, "Ali Can");
        s.see("p1", Some("F1"), "Ali Can");
        assert_eq!(s.finish("ME", true), vec![p(Some("F1"), "Ali Can")]);
    }

    #[test]
    fn unidentified_peer_of_a_direct_call_is_the_target() {
        let mut s = SeenPeople::default();
        s.set_target("F1", "Ali");
        s.see("p1", None, "Başka Ad");
        assert_eq!(s.finish("ME", true), vec![p(Some("F1"), "Ali")]);
    }

    #[test]
    fn target_that_never_came_stays_and_others_too() {
        let mut s = SeenPeople::default();
        s.set_target("F1", "Ali");
        s.see("p2", Some("F2"), "Veli");
        s.see("p3", None, "Misafir");
        assert_eq!(s.finish("ME", false), vec![p(Some("F1"), "Ali"), p(Some("F2"), "Veli"), p(None, "Misafir")]);
    }

    #[test]
    fn reconnect_with_a_new_peer_id_and_my_other_device() {
        let mut s = SeenPeople::default();
        s.see("p1", None, "Ali");
        s.see("p2", Some("F1"), "Ali");
        s.see("p9", Some("ME"), "Ben");
        assert_eq!(s.finish("ME", false), vec![p(Some("F1"), "Ali")]);
    }

    #[test]
    fn two_devices_of_one_account_and_two_guests() {
        let mut s = SeenPeople::default();
        s.see("a", Some("F1"), "Ali");
        s.see("b", None, "Ali telefon");
        s.see("c", None, "Misafir");
        s.see("b", Some("F1"), "Ali");
        s.see("d", None, "Misafir");
        assert_eq!(s.finish("ME", false), vec![p(Some("F1"), "Ali"), p(None, "Misafir")]);
        assert!(SeenPeople::default().finish("ME", true).is_empty());
    }
}
