//! Uebergaenge (Stufe 6c): Eigenschaften des gewaehlten Uebergangs (Art, Dauer,
//! auf alle Schnitte anwenden). Gewaehlt wird er am Knopf auf dem Schnitt in der
//! Timeline (`Zeitleiste::ue_auswahl`).

use super::App;
use crate::grafik::{Stil, R};
use crate::projekt::{UeArt, Uebergang, UE_DAUER, UE_MAX, UE_MIN};
use crate::ui::{self, KnopfArt, ReglerPhase, Ui};

impl App {
    /// Uebergang am Anfang des Clips `id` entfernen (Entf)
    pub(super) fn uebergang_entfernen(&mut self, id: u32) {
        if let Some(c) = self.projekt.clip(id).filter(|c| c.uebergang.art != UeArt::Keiner).copied() {
            self.projekt.merken();
            self.projekt.uebergang_setzen(id, Uebergang { art: UeArt::Keiner, ..c.uebergang });
        }
    }

    /// Eigenschaften des Uebergangs am Anfang des Clips `id`
    pub(super) fn uebergang_regler(&mut self, ui: &Ui, r: R, id: u32) {
        let g = ui.g;
        let Some(i) = self.projekt.index(id) else { return };
        let u = self.projekt.clips[i].uebergang;
        let max = self.projekt.ueberlappung_max(i);
        let mut y = r.y;
        let titel = |t: &str, y: &mut f32| {
            *y += 6.0;
            g.text(t, R::neu(r.x, *y, r.w, 18.0), Stil::ui(11.0), ui::LEISE);
            *y += 22.0;
        };

        titel("ÜBERGANG", &mut y);
        // Art: zwei Spalten
        let bw = (r.w - 6.0) / 2.0;
        for (j, art) in UeArt::ALLE.iter().enumerate() {
            let k = R::neu(r.x + (j % 2) as f32 * (bw + 6.0), y + (j / 2) as f32 * 34.0, bw, 28.0);
            let an = u.art == *art;
            if ui.knopf(k, None, art.name(), if an { KnopfArt::Primaer } else { KnopfArt::Normal }, max >= UE_MIN || *art == UeArt::Keiner) && !an {
                self.projekt.merken();
                let dauer = if u.dauer >= UE_MIN { u.dauer } else { UE_DAUER };
                self.projekt.uebergang_setzen(id, Uebergang { art: *art, dauer });
            }
        }
        y += 3.0 * 34.0 + 4.0;

        // Dauer
        let wirksam = self.projekt.ueberlappung(i);
        if max < UE_MIN {
            g.text("Die Clips an diesem Schnitt sind zu kurz für einen Übergang.", R::neu(r.x, y, r.w, 34.0), Stil::ui(11.5).umbrechen(), ui::WARN);
            return;
        }
        if u.art != UeArt::Keiner {
            let zeile = R::neu(r.x, y, r.w, 24.0);
            let (kr, rest) = zeile.links_ab(70.0);
            let (wr, rr) = rest.rechts_ab(50.0);
            g.text("Dauer", kr, Stil::ui(12.0), ui::LEISE);
            g.text(&format!("{wirksam:.1} s"), wr, Stil::ui(11.5).rechts(), ui::TEXT);
            let obere = max.min(UE_MAX) as f32;
            let neu = if ui.doppel_in(rr) {
                self.projekt.merken();
                Some((UE_DAUER as f32, ReglerPhase::Ende))
            } else {
                ui.regler(rr, (wirksam as f32).min(obere), UE_MIN as f32, obere).map(|(v, p)| ((v * 10.0).round() / 10.0, p))
            };
            if let Some((v, phase)) = neu {
                if phase == ReglerPhase::Start {
                    self.projekt.merken();
                }
                self.projekt.uebergang_setzen(id, Uebergang { art: u.art, dauer: (v as f64).max(UE_MIN) });
                if phase == ReglerPhase::Ende {
                    self.projekt.merken_ohne_wirkung_verwerfen();
                }
            }
            y += 30.0;
            if u.dauer > max + 1e-6 {
                g.text("Gekürzt: höchstens die halbe Länge der beiden Clips.", R::neu(r.x, y, r.w, 18.0), Stil::ui(11.0), ui::WARN);
                y += 20.0;
            }
        }

        // Auf alle Schnitte
        y += 6.0;
        let alle = R::neu(r.x, y, r.w, 28.0);
        if ui.knopf(alle, None, "Auf alle Schnitte anwenden", KnopfArt::Normal, self.projekt.clips.len() > 2) {
            self.projekt.merken();
            let ids: Vec<u32> = self.projekt.clips.iter().skip(1).map(|c| c.id).collect();
            for x in ids {
                self.projekt.uebergang_setzen(x, Uebergang { art: u.art, dauer: if u.dauer >= UE_MIN { u.dauer } else { UE_DAUER } });
            }
            self.projekt.merken_ohne_wirkung_verwerfen();
        }
        y += 40.0;
        if y + 50.0 < r.unten() {
            let hinweis = "Beim Übergang laufen das Ende des einen und der Anfang des nächsten Clips gleichzeitig – das Video wird um diese Zeit kürzer. Entf entfernt den Übergang.";
            g.text(hinweis, R::neu(r.x, y, r.w, 64.0), Stil::ui(11.0).umbrechen(), ui::LEISE);
        }
    }
}
