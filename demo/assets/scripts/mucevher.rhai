// Mücevher: hırsız tetikleyicisine girince toplanır ve kendini yok eder.
//
// Bütün mücevherler bu dosyayı paylaşır; `toplanan` hepsinin ortak sayacıdır (Rust okur).

let toplanan = 0;
let alindi = #{};     // `${id}` -> true

fn on_entity_update(id, dt, props) {
    if this.alindi[`${id}`] ?? false { return; }
    let hirsiz = scene::find_by_name("hirsiz");
    // Bu kareden önceki her fizik adımının tetikleyici olayları, her biri bir kez.
    for ev in physics::triggers() {
        if ev.status == "enter" && ev.trigger_id == id && ev.other_id == hirsiz {
            this.alindi[`${id}`] = true;
            this.toplanan += 1;
            entity::destroy(id);
            return;
        }
    }
}
