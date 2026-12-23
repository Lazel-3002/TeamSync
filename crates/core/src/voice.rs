//! Mikrofonun gerçekten açık olup olmadığına karar veren tek kural.

/// Kullanıcının kendi tercihi (`own`) hiçbir durumda ezilmez; kurucu susturması,
/// sağırlık ve Bas-Konuş yalnızca sonucu etkiler ve bitince tercihe dönülür.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mic {
    pub own: bool,
    pub server_muted: bool,
    pub deafened: bool,
    pub ptt: bool,
    pub ptt_held: bool,
}

impl Mic {
    pub fn open(self) -> bool {
        !self.server_muted && !self.deafened && if self.ptt { self.ptt_held } else { self.own }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: Mic = Mic { own: true, server_muted: false, deafened: false, ptt: false, ptt_held: false };

    #[test]
    fn preference_survives() {
        assert!(ON.open());
        // Sağırken kurucu susturmayı kaldırsa da mikrofon açılmaz.
        let deaf = Mic { deafened: true, ..ON };
        assert!(!deaf.open() && !Mic { server_muted: true, ..deaf }.open());
        // Kendini susturan biri sağırlıktan ya da Bas-Konuş'tan çıkınca susturulmuş kalır.
        let own_off = Mic { own: false, ..ON };
        assert!(!own_off.open());
        assert!(!Mic { ptt: true, ..own_off }.open());
        assert!(Mic { ptt: true, ptt_held: true, ..own_off }.open());
    }

    #[test]
    fn push_to_talk() {
        let ptt = Mic { ptt: true, ..ON };
        assert!(!ptt.open(), "tuşa basılmadan kapalı");
        assert!(Mic { ptt_held: true, ..ptt }.open());
        assert!(!Mic { ptt_held: true, deafened: true, ..ptt }.open());
        assert!(!Mic { ptt_held: true, server_muted: true, ..ptt }.open());
    }
}
