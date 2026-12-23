//! Kurucu koltuğu: odada her an tek kurucu olmasını sağlayan saf mantık.
//!
//! Medya tam örgüdür; kurucunun yalnızca yönetim yetkileri vardır. Kurucu
//! ayrılınca kimse düşmez, rol el değiştirir. Her istemci aynı kuralları
//! çalıştırır ve veri kanalından gelen `founder_claim` duyurularıyla aynı
//! kişide buluşur:
//!  • daha yüksek dönem (term) = devir ya da haleflik,
//!  • eşit dönem = çakışma: odaya önce giren (eşitlikte küçük kimlik) kazanır,
//!  • bağlantısı kopup yalnız kalan kurucu, grup geri gelince gruba uyar
//!    (`solo`). Bu alan olmadan iki tarafın da dönemi ≥ 1 ise odada kalıcı
//!    olarak iki kurucu kalıyordu.
//! Durumu ve ağı `crates/ui/src/moderation.rs` yönetir.

/// Bir duyurunun hâlâ geçerli sayıldığı süre (duyurular 5 sn'de bir gelir).
pub const CLAIM_FRESH_MS: f64 = 15_000.0;
/// Grup geri geldikten sonra uyma / yeni bağlantı sayılma süresi.
pub const REJOIN_MS: f64 = 60_000.0;
const RELAY_PENALTY_MS: f64 = 50.0;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ConnScore {
    pub rtt: f64,
    pub relay: bool,
}

impl ConnScore {
    pub fn effective(self) -> f64 {
        self.rtt + if self.relay { RELAY_PENALTY_MS } else { 0.0 }
    }
    /// 10 ms'lik kova: küçük ölçüm farkları istemcileri ayrıştırmasın.
    pub fn bucket(self) -> i64 {
        (self.effective() / 10.0).round() as i64
    }
}

/// Odadaki bir kişi (kendim dahil).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Person {
    pub id: String,
    /// Odaya giriş damgası; 0 = bilinmiyor.
    pub joined_at: f64,
    pub moderator: bool,
    /// Telefon istemcisi kurucu duyurusu yapmaz ve devri anlamaz.
    pub phone: bool,
    pub banned: bool,
    /// Taze bağlantı skoru (`ConnScore::bucket`).
    pub score: Option<i64>,
    /// Veri kanalının açıldığı an; 0 = kapalı.
    pub dc_open_at: f64,
}

/// Damgası bilinmeyen (0) en sona düşer; eşitlikte kimlik sırası.
pub fn before(a: &Person, b: &Person) -> bool {
    order(a, b) == std::cmp::Ordering::Less
}

fn order(a: &Person, b: &Person) -> std::cmp::Ordering {
    let k = |j: f64| if j > 0.0 { j } else { f64::MAX };
    k(a.joined_at).total_cmp(&k(b.joined_at)).then_with(|| a.id.cmp(&b.id))
}

/// Kurucu düşünce yerine geçecek kişi; `alive` ayrılanı içermez.
pub fn successor(alive: &[Person], auto_host: bool) -> Option<String> {
    let mut list: Vec<&Person> = alive.iter().filter(|p| !p.phone && !p.banned).collect();
    if auto_host && !list.is_empty() && list.iter().all(|p| p.score.is_some()) {
        list.sort_by(|a, b| a.score.cmp(&b.score).then_with(|| order(a, b)));
        return list.first().map(|p| p.id.clone());
    }
    list.sort_by(|a, b| b.moderator.cmp(&a.moderator).then_with(|| order(a, b)));
    list.first().map(|p| p.id.clone())
}

#[derive(Clone, Debug, PartialEq)]
pub struct Claim {
    pub term: u32,
    /// Gönderen bağlantısı kopup yalnız mı kalmıştı? `None`: alanı bilmeyen
    /// eski sürüm.
    pub solo: Option<bool>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Verdict {
    /// Duyuran kişi artık kurucum. `was_me`: koltuğu ben bıraktım.
    Accepted { changed: bool, was_me: bool },
    /// Kabul edilmedi; `reply`: kendi duyurumu ona hemen yolla.
    Rejected { reply: bool },
}

#[derive(Clone, Debug, PartialEq)]
pub enum Left {
    /// Sıradaki kimse yok.
    Nobody,
    /// Yeni kurucu benim (dönem artırıldı, duyur).
    Me,
    /// Yerel tahmin ya da bekleyen duyuru.
    Other(String),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seat {
    pub founder: Option<String>,
    pub term: u32,
    pub confirmed: bool,
    /// Kurucum düşerse uygulanacak daha yüksek dönemli duyuru.
    pending: Option<(String, u32, f64)>,
    /// Kabul etmediğim son duyuru; kurucum susarsa buna geçilir.
    other: Option<(String, u32, f64)>,
    yield_until: f64,
    /// Kurucumun son duyurusu (ya da onu öğrendiğim an).
    heard_at: f64,
}

impl Seat {
    pub fn start(me: Option<&str>) -> Seat {
        Seat { founder: me.map(str::to_string), confirmed: me.is_some(), ..Default::default() }
    }

    pub fn is(&self, id: &str) -> bool {
        self.founder.as_deref() == Some(id)
    }

    pub fn yields(&self, now: f64) -> bool {
        now < self.yield_until
    }

    /// Odada yalnız kaldım (herkes düştü).
    pub fn on_alone(&mut self) {
        self.yield_until = f64::INFINITY;
    }

    /// Biri (yeniden) göründü: uyma süresi buradan başlar.
    pub fn on_peer(&mut self, now: f64) {
        if self.yield_until == f64::INFINITY {
            self.yield_until = now + REJOIN_MS;
        }
    }

    /// Uykudan uyanış: ben yokken grup yeni kurucu seçmiş olabilir.
    pub fn on_wake(&mut self, now: f64) {
        if self.yield_until != f64::INFINITY {
            self.yield_until = now + REJOIN_MS;
        }
    }

    pub fn set(&mut self, id: &str, term: u32, confirmed: bool, now: f64) {
        self.founder = Some(id.to_string());
        self.term = term;
        self.confirmed = confirmed;
        self.pending = None;
        self.other = None;
        self.heard_at = now;
    }

    /// Hello'dan öğrenilen kurucu: dönem ve kesinlik duyuruyla gelir.
    pub fn hear_hello(&mut self, id: &str, now: f64) {
        if !self.is(id) {
            self.founder = Some(id.to_string());
            self.heard_at = now;
        }
    }

    pub fn clear(&mut self) {
        *self = Seat::default();
    }

    /// Hello'daki kurucu bayrağı: yalnızca kurucu bilinmiyorsa, zaten oysa ya da
    /// bilinen kurucu odada değilse kabul edilir.
    pub fn accepts_hello(&self, me: &str, id: &str, alive: impl Fn(&str) -> bool) -> bool {
        match self.founder.as_deref() {
            Some(f) if f == me => false,
            None => true,
            Some(f) => f == id || !alive(f),
        }
    }

    fn founder_accepts(&self, me: &Person, from: &Person, c: &Claim, now: f64) -> bool {
        let mine = self.yields(now);
        let fresh = mine || self.term == 0 || (from.dc_open_at > 0.0 && now - from.dc_open_at < REJOIN_MS);
        let equal = before(from, me);
        match c.solo {
            // Birimiz yalnız kalmıştı: yalnız olan gruba uyar. 0. dönem odayı
            // açan kişidir; orada kimin önce girdiğine bakılır (yalnız bekleyen
            // kurucu, sonradan giren birine koltuğu kaptırmasın).
            Some(false) if mine => c.term > 0 || equal,
            Some(true) if !mine => self.term == 0 && equal,
            Some(_) if c.term == self.term => equal,
            Some(_) => c.term > self.term && fresh,
            // Eski sürüm: benim duyurumu kabul etmeyeceği her durumda ben uyarım.
            None if c.term == self.term => equal,
            None if c.term > self.term => fresh,
            None => c.term > 0 && fresh,
        }
    }

    /// `current`: bildiğim kurucu, hâlâ odadaysa.
    pub fn on_claim(&mut self, me: &Person, from: &Person, current: Option<&Person>, c: &Claim, now: f64) -> Verdict {
        let am = self.is(&me.id);
        let same = self.is(&from.id);
        let mut hold = false;
        let accept = if same {
            c.term >= self.term
        } else if am {
            self.founder_accepts(me, from, c, now)
        } else {
            match current {
                None => true,
                Some(_) if c.solo == Some(true) => false, // birazdan gruba uyacak
                Some(cur) if c.term == self.term => before(from, cur),
                Some(_) => {
                    hold = c.term > self.term && self.confirmed;
                    c.term > self.term && !self.confirmed
                }
            }
        };
        if same {
            self.heard_at = now;
        }
        if accept {
            self.set(&from.id, c.term, true, now);
            if am {
                self.yield_until = 0.0;
            }
            return Verdict::Accepted { changed: !same, was_me: am };
        }
        if hold {
            self.pending = Some((from.id.clone(), c.term, now));
        }
        if !am && !same {
            self.other = Some((from.id.clone(), c.term, now));
        }
        Verdict::Rejected { reply: am }
    }

    fn fresh(claim: &Option<(String, u32, f64)>, alive: impl Fn(&str) -> bool, now: f64) -> Option<(String, u32)> {
        claim.as_ref().filter(|(id, _, at)| now - at < CLAIM_FRESH_MS && alive(id)).map(|(id, t, _)| (id.clone(), *t))
    }

    /// Kurucu odadan düştü. `alive` kendimi de içerir, düşeni içermez.
    pub fn on_left(&mut self, me: &str, alive: &[Person], auto_host: bool, now: f64) -> Left {
        if let Some((id, term)) = Self::fresh(&self.pending, |i| alive.iter().any(|p| p.id == i), now) {
            self.set(&id, term, true, now);
            return Left::Other(id);
        }
        match successor(alive, auto_host) {
            None => {
                self.founder = None;
                self.confirmed = false;
                self.pending = None;
                self.other = None;
                Left::Nobody
            }
            Some(id) if id == me => {
                self.set(&id, self.term + 1, true, now);
                Left::Me
            }
            Some(id) => {
                self.set(&id, self.term, false, now);
                Left::Other(id)
            }
        }
    }

    /// Kurucum duyuru yapmayı bıraktı (ör. koltuğu sessizce devreden eski
    /// sürüm), başkası ise kendini duyuruyor: ona geç.
    pub fn on_tick(&mut self, me: &str, alive: impl Fn(&str) -> bool, now: f64) -> Option<String> {
        if self.is(me) || now - self.heard_at < CLAIM_FRESH_MS {
            return None;
        }
        let (id, term) = Self::fresh(&self.other, alive, now)?;
        self.set(&id, term, true, now);
        Some(id)
    }
}

/// "Kurucu: bağlantısı en iyi olan": biri üst üste 3 değerlendirmede ≥ %30 ve
/// ≥ 40 ms daha iyiyse koltuk ona geçer.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct AutoHost {
    streak: Option<(String, u32)>,
}

impl AutoHost {
    pub const MIN_GAP_MS: f64 = 60_000.0;
    pub const EVAL_MS: f64 = 20_000.0;

    pub fn reset(&mut self) {
        self.streak = None;
    }

    /// `others`: aday kişiler ve etkin skorları (veri kanalı açık, telefon ve
    /// yasaklı değil). Devredilecek kişiyi döndürür.
    pub fn evaluate(&mut self, mine: Option<f64>, others: &[(String, f64)], since_handover: f64) -> Option<String> {
        let best = others.iter().min_by(|a, b| a.1.total_cmp(&b.1));
        let (Some(mine), Some((id, eff))) = (mine, best) else {
            self.streak = None;
            return None;
        };
        if !(*eff <= mine * 0.7 && mine - eff >= 40.0) {
            self.streak = None;
            return None;
        }
        let n = match &self.streak {
            Some((s, n)) if s == id => n + 1,
            _ => 1,
        };
        self.streak = Some((id.clone(), n));
        if n < 3 || since_handover < Self::MIN_GAP_MS {
            return None;
        }
        self.streak = None;
        Some(id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn p(id: &str, joined: f64) -> Person {
        Person { id: id.into(), joined_at: joined, ..Default::default() }
    }

    #[test]
    fn successor_order() {
        let mut a = p("a", 30.0);
        let b = p("b", 10.0);
        let mut c = p("c", 20.0);
        assert_eq!(successor(&[a.clone(), b.clone(), c.clone()], false).as_deref(), Some("b"));
        c.moderator = true;
        assert_eq!(successor(&[a.clone(), b.clone(), c.clone()], false).as_deref(), Some("c"));
        assert_eq!(successor(&[p("x", 0.0), p("y", 5.0)], false).as_deref(), Some("y"));
        a.score = Some(3);
        let (mut b2, mut c2) = (b, c);
        b2.score = Some(9);
        c2.score = Some(5);
        assert_eq!(successor(&[a.clone(), b2.clone(), c2.clone()], true).as_deref(), Some("a"));
        a.phone = true;
        assert_eq!(successor(&[a, b2, c2], true).as_deref(), Some("c"));
    }

    #[test]
    fn auto_host_needs_three_rounds() {
        let mut h = AutoHost::default();
        let o = vec![("b".to_string(), 40.0), ("c".to_string(), 90.0)];
        assert_eq!(h.evaluate(Some(120.0), &o, 1e9), None);
        assert_eq!(h.evaluate(Some(120.0), &o, 1e9), None);
        assert_eq!(h.evaluate(Some(120.0), &o, 1e9).as_deref(), Some("b"));
        assert_eq!(h.evaluate(Some(60.0), &o, 1e9), None); // 20 ms fark yetmez
    }

    // --- çok istemcili benzetim -------------------------------------------

    /// 1.0.20'nin (founder_claim, solo alanı yok) kuralı.
    fn old_accepts(seat: &Seat, me: &Person, from: &Person, current: Option<&Person>, term: u32) -> bool {
        if seat.is(&from.id) {
            term >= seat.term
        } else if seat.is(&me.id) {
            if term > seat.term {
                seat.term == 0
            } else {
                term == seat.term && before(from, me)
            }
        } else {
            match current {
                None => true,
                Some(_) if term > seat.term => !seat.confirmed,
                Some(cur) => term == seat.term && before(from, cur),
            }
        }
    }

    struct Client {
        me: Person,
        seat: Seat,
        old: bool,
        /// kimlik → veri kanalının açıldığı an
        peers: BTreeMap<String, f64>,
    }

    struct Sim {
        now: f64,
        clients: Vec<Client>,
        rng: u64,
    }

    impl Sim {
        fn rand(&mut self, n: u64) -> u64 {
            self.rng ^= self.rng << 13;
            self.rng ^= self.rng >> 7;
            self.rng ^= self.rng << 17;
            self.rng % n
        }

        fn person(&self, id: &str, dc: f64) -> Person {
            let c = self.clients.iter().find(|c| c.me.id == id).unwrap();
            Person { dc_open_at: dc, ..c.me.clone() }
        }

        fn drop_link(&mut self, a: usize, b: usize) {
            for (x, y) in [(a, b), (b, a)] {
                let gone = self.clients[y].me.id.clone();
                if self.clients[x].peers.remove(&gone).is_none() {
                    continue;
                }
                let mut alive: Vec<Person> = self.clients[x].peers.keys().map(|k| self.person(k, 0.0)).collect();
                alive.push(self.clients[x].me.clone());
                let now = self.now;
                let c = &mut self.clients[x];
                if c.seat.is(&gone) {
                    let id = c.me.id.clone();
                    c.seat.on_left(&id, &alive, false, now);
                }
                if c.peers.is_empty() && !c.old {
                    c.seat.on_alone();
                }
            }
        }

        fn add_link(&mut self, a: usize, b: usize) {
            for (x, y) in [(a, b), (b, a)] {
                let other = self.clients[y].me.id.clone();
                let founder = self.clients[y].seat.is(&other);
                let now = self.now;
                let c = &mut self.clients[x];
                if c.peers.insert(other.clone(), now).is_none() {
                    c.seat.on_peer(now);
                    let me = c.me.id.clone();
                    if founder && c.seat.accepts_hello(&me, &other, |i| c.peers.contains_key(i) && i != other) {
                        c.seat.hear_hello(&other, now);
                    }
                }
            }
        }

        fn deliver(&mut self, from: usize, to: usize) {
            let (fid, term, solo) = {
                let f = &self.clients[from];
                if !f.seat.is(&f.me.id) {
                    return;
                }
                (f.me.id.clone(), f.seat.term, (!f.old).then(|| f.seat.yields(self.now)))
            };
            let Some(dc) = self.clients[to].peers.get(&fid).copied() else { return };
            let from_p = self.person(&fid, dc);
            let cur = self.clients[to].seat.founder.clone().filter(|f| self.clients[to].peers.contains_key(f)).map(|f| self.person(&f, 0.0));
            let now = self.now;
            let mut announce = None;
            {
                let c = &mut self.clients[to];
                let me = c.me.clone();
                if c.old {
                    let was = c.seat.is(&me.id);
                    if old_accepts(&c.seat, &me, &from_p, cur.as_ref(), term) {
                        let t = c.seat.term.max(term);
                        c.seat.set(&fid, t, true, now);
                    } else if term > c.seat.term && !was {
                        c.seat.pending = Some((fid.clone(), term, now));
                    }
                } else if let Verdict::Accepted { was_me: true, .. } = c.seat.on_claim(&me, &from_p, cur.as_ref(), &Claim { term, solo }, now) {
                    announce = Some(me.id);
                }
            }
            // Koltuğu bırakan, kendi grubuna devri bildirir (transfer_ownership).
            if let Some(me) = announce {
                for c in &mut self.clients {
                    if c.peers.contains_key(&me) && c.seat.is(&me) {
                        c.seat.set(&fid, term, true, now);
                    }
                }
            }
        }

        fn round(&mut self) {
            self.now += 5000.0;
            let n = self.clients.len();
            let mut pairs: Vec<(usize, usize)> = (0..n).flat_map(|a| (0..n).filter(move |b| *b != a).map(move |b| (a, b))).collect();
            for i in (1..pairs.len()).rev() {
                let j = self.rand(i as u64 + 1) as usize;
                pairs.swap(i, j);
            }
            for (a, b) in pairs {
                self.deliver(a, b);
            }
            let now = self.now;
            for c in self.clients.iter_mut().filter(|c| !c.old) {
                let me = c.me.id.clone();
                let peers = &c.peers;
                c.seat.on_tick(&me, |i| peers.contains_key(i), now);
            }
        }

        fn agreed(&self) -> Result<String, String> {
            let f: Vec<_> = self.clients.iter().map(|c| c.seat.founder.clone().unwrap_or_default()).collect();
            if f.iter().all(|x| !x.is_empty() && *x == f[0]) {
                Ok(f[0].clone())
            } else {
                Err(format!("{f:?} dönemler {:?}", self.clients.iter().map(|c| c.seat.term).collect::<Vec<_>>()))
            }
        }
    }

    fn sim(seed: u64, n: usize, old: usize) -> Sim {
        let mut s = Sim { now: 1_000_000.0, clients: Vec::new(), rng: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1 };
        for i in 0..n {
            let id = format!("{}{i}", ["m", "c", "x", "a", "q"][(s.rand(5)) as usize]);
            let joined = s.now + i as f64 * 1000.0;
            let founder = i == 0 || s.rand(4) == 0; // sv-/gc- odalarında birden çok kişi "kuran" olabilir
            s.clients.push(Client { me: p(&id, joined), seat: Seat::start(founder.then_some(id.as_str())), old: i < old, peers: BTreeMap::new() });
        }
        for a in 0..n {
            for b in a + 1..n {
                s.add_link(a, b);
            }
        }
        for _ in 0..3 {
            s.round();
        }
        s
    }

    fn storm(seed: u64, n: usize, old: usize) {
        let mut s = sim(seed, n, old);
        for step in 0..6 {
            // Rastgele bölünme: herkes 0 ya da 1. tarafta.
            let side: Vec<u64> = (0..n).map(|_| s.rand(2)).collect();
            for a in 0..n {
                for b in a + 1..n {
                    if side[a] != side[b] {
                        s.drop_link(a, b);
                    }
                }
            }
            for _ in 0..s.rand(30) + 1 {
                s.round();
            }
            for a in 0..n {
                for b in a + 1..n {
                    s.add_link(a, b);
                }
            }
            for _ in 0..8 {
                s.round();
            }
            if let Err(e) = s.agreed() {
                panic!("tohum {seed} n={n} eski={old} adım {step}: {e}");
            }
        }
    }

    #[test]
    fn partitions_heal_to_one_founder() {
        for seed in 1..400 {
            for n in 2..6 {
                storm(seed, n, 0);
            }
        }
    }

    #[test]
    fn partitions_heal_with_one_old_client() {
        for seed in 1..400 {
            for n in 2..5 {
                storm(seed, n, 1);
            }
        }
    }

    #[test]
    fn lone_founder_keeps_seat_against_newcomer() {
        let mut s = sim(7, 2, 0);
        s.drop_link(0, 1);
        for _ in 0..20 {
            s.round();
        }
        let lone = s.clients[0].me.id.clone();
        assert!(s.clients[0].seat.is(&lone));
        // Yeni biri odayı "kuran" olarak açıyor (ses kanalı): bekleyen kurucu kalır.
        s.clients[1] = Client { me: p("zz", s.now), seat: Seat::start(Some("zz")), old: false, peers: BTreeMap::new() };
        s.add_link(0, 1);
        for _ in 0..3 {
            s.round();
        }
        assert_eq!(s.agreed().as_deref(), Ok(lone.as_str()));
    }

    #[test]
    fn stable_founder_is_not_dethroned() {
        // Uzun süredir bağlı bir üye durup dururken yüksek dönem iddia ederse
        // dönemi ≥ 1 olan kurucu koltuğu bırakmaz.
        let mut seat = Seat::start(Some("a"));
        seat.term = 1;
        let from = Person { dc_open_at: 1.0, ..p("b", 5.0) };
        let v = seat.on_claim(&p("a", 1.0), &from, None, &Claim { term: 900, solo: Some(false) }, 10.0 * REJOIN_MS);
        assert_eq!(v, Verdict::Rejected { reply: true });
    }
}
