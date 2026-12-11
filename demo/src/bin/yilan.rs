//! # Yılan — masaüstü
//!
//! Oyunun kendisi `games/assets/scripts/yilan.rhai`'de, onu çalıştıran `games/src/yilan.rs`'te:
//! tarayıcı yapısı (`demo-web`, `?oyun=yilan`) da aynı oyunu çalıştırıyor. `yilan --test` pencere
//! açmaz: yapay zekâ tahtayı doldurur, sonra devralma, parmakla dönüş ve dikey ekran denenir.

fn main() {
    if std::env::args().any(|a| a == "--test") {
        gizmo::simple::run_self_test(games::yilan::self_test);
    }
    games::yilan::app().run().expect("uygulama çalıştırılamadı");
}
