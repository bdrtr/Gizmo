// Hırsız: avlunun güney ucundan çıkar, üç devriye hattını geçer, kuzeydeki mücevherleri toplar.
// Bir bekçiye `YAKALAMA` metreden fazla yaklaşırsa yakalanır.
//
// `props.oto`: otomatik pilot. "dikkatli" bir hattı yalnız oradaki bekçi geçiş boyunca uzak
// kalacaksa geçer; "dalgin" hiç beklemez. Yoksa elle: ok tuşları ya da WASD.

let durum = "oynuyor";   // "oynuyor" | "yakalandi" | "kazandi"  (Rust okur)
let yakalayan = "";
let bekleme = 0.0;       // bir hattın önünde beklenen toplam süre, saniye (Rust okur)

const HIZ = 4.0;
const YAKALAMA = 1.0;
const HATLAR = [-4.0, 0.0, 4.0];          // bekçilerin z'si, güneyden kuzeye
const BANT = 1.0;                         // hattın iki yanındaki tehlikeli şerit
// Hatların arasındaki bekleme sıraları; sonuncusu mücevherlerin.
const SIRALAR = [-6.0, -2.0, 2.0, 6.5];
const UC = 6.0;                           // bekçilerin x uçları
const PAY = 0.7;                          // tahminin hatasına bırakılan pay

let sira = 0;           // gidilen sıra, SIRALAR'da
let geciyor = false;    // bir hattı geçiyor mu (karar verildi, dönüş yok)
let supurme = -6.5;     // son sırada gidilen x
let onceki = #{};       // bekçi `${id}` -> önceki x (hız tahmini için)
let hizlar = #{};       // bekçi `${id}` -> tahmini x hızı

// Hatların bekçileri, güneyden kuzeye; sahnede olmayanın yerinde ().
fn bekciler() {
    let l = [];
    for i in 0..HATLAR.len() {
        l.push(scene::find_by_name(`bekci${i + 1}`));
    }
    l
}

fn mucevher_kaldi() {
    for id in scene::get_all_entities() {
        if entity::get_name(id) == "mucevher" { return true; }
    }
    false
}

// Bir bekçinin `t` saniye sonraki x'i: uçlarda geri dönerek.
fn ileri_x(x, v, t) {
    let u = (x + v * t + UC) % (4.0 * UC);
    if u < 0.0 { u += 4.0 * UC; }   // Rhai'nin %'si eksi çıkabilir; burada hep [0, 4·UC)
    if u > 2.0 * UC { u = 4.0 * UC - u; }
    u - UC
}

// `z0`'dan çıkıp `x`'te hat `zl`'yi geçmek güvenli mi?
fn guvenli(bekci, x, z0, zl) {
    let v = this.hizlar[`${bekci}`];
    if v == () { return false; }
    let gx = entity::get_position(bekci).x;
    let t0 = (zl - BANT - z0) / HIZ - 0.15;
    let t1 = (zl + BANT - z0) / HIZ + 0.15;
    let t = max(0.0, t0);
    while t <= t1 {
        if (ileri_x(gx, v, t) - x).abs() < YAKALAMA + PAY { return false; }
        t += 0.05;
    }
    true
}

// [vx, vz]
fn otomatik(id, p, dt, props) {
    let hedef_z = SIRALAR[this.sira];
    if this.sira == SIRALAR.len() - 1 && (p.z - hedef_z).abs() < 0.1 {
        // Son sıra: önce sola, sonra sağa süpür.
        if (p.x - this.supurme).abs() < 0.1 { this.supurme = 6.5; }
        return [if this.supurme > p.x { HIZ } else { -HIZ }, 0.0];
    }
    if (p.z - hedef_z).abs() < 0.05 && !this.geciyor {
        // Bir sıradayız: sıradaki hattı geçmeye karar ver.
        let hat = this.sira;   // SIRALAR[sira] ile SIRALAR[sira + 1] arasındaki hat
        let b = bekciler()[hat];
        if props.oto == "dalgin" || b == () || this.guvenli(b, p.x, p.z, HATLAR[hat]) {
            this.sira += 1;
            this.geciyor = true;
        } else {
            this.bekleme += dt;
        }
        return [0.0, 0.0];
    }
    // Hedef sıraya yürü.
    let dz = hedef_z - p.z;
    if dz.abs() <= HIZ * dt {
        this.geciyor = false;
        return [0.0, dz / dt];
    }
    [0.0, if dz > 0.0 { HIZ } else { -HIZ }]
}

// [vx, vz]
fn elle() {
    let vx = 0.0;
    let vz = 0.0;
    if input::is_pressed("left") || input::is_pressed("a") { vx -= HIZ; }
    if input::is_pressed("right") || input::is_pressed("d") { vx += HIZ; }
    if input::is_pressed("up") || input::is_pressed("w") { vz += HIZ; }
    if input::is_pressed("down") || input::is_pressed("s") { vz -= HIZ; }
    [vx, vz]
}

fn on_entity_update(id, dt, props) {
    // Bekçilerin hızı, iki karenin konum farkından.
    for b in bekciler() {
        if b == () { continue; }
        let k = `${b}`;
        let x = entity::get_position(b).x;
        let o = this.onceki[k];
        if o != () && dt > 0.0 { this.hizlar[k] = (x - o) / dt; }
        this.onceki[k] = x;
    }
    let v = entity::get_velocity(id);
    if this.durum != "oynuyor" {
        entity::set_velocity(id, 0, v.y, 0);
        return;
    }
    let p = entity::get_position(id);
    let hepsi = bekciler();
    for i in 0..hepsi.len() {
        let b = hepsi[i];
        if b == () { continue; }
        let q = entity::get_position(b);
        let dx = q.x - p.x;
        let dz = q.z - p.z;
        if dx * dx + dz * dz < YAKALAMA * YAKALAMA {
            this.durum = "yakalandi";
            this.yakalayan = `bekci${i + 1}`;
            entity::set_velocity(id, 0, v.y, 0);
            return;
        }
    }
    if !mucevher_kaldi() {
        this.durum = "kazandi";
        entity::set_velocity(id, 0, v.y, 0);
        return;
    }
    let hiz = if props.oto != () { this.otomatik(id, p, dt, props) } else { elle() };
    entity::set_velocity(id, hiz[0], v.y, hiz[1]);
}
