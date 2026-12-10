// Kırıcı: bir tuğla kırma oyunu, bütün kuralları burada, Rhai'de. Rust tarafı yalnız sahneyi
// (kamera, ışık) kurar, `PlayLoop` ile oynatır ve skoru HUD'a yazar (`skor`, `durum`,
// `kalan` değerlerini okuyarak). Duvarlar, tuğlalar, raket ve top buradan doğar.
//
// Oyun XY düzleminde: x sağa, y yukarı. Top yerçekimsiz; hızını bu betik sabit tutar.

const GENISLIK = 10.0;    // duvarlar arası
const TAVAN = 12.0;
const HIZ = 7.0;
const TOP_R = 0.2;
const RAKET_Y = 0.6;
const RAKET_YARI = 0.9;
const SIRA = 4;
const SUTUN = 8;
// Topun yönü: yatay bileşen en az bu kadar, ki top duvara çözücünün sekme eşiğinin (1 m/s)
// üstünde çarpsın — altında çarpan top sekmez, duvar boyunca dikey bir döngüye girer. Dikey
// bileşen en az bu kadar, ki top sonsuza dek yatay sekmesin.
const MIN_YATAY = 0.25;
const MIN_DIKEY = 0.35;
// Raketin kenarına değen top bu açıyla (dikeyden, radyan) çıkar; ortasına değen dik çıkar.
const RAKET_ACI = 1.05;

let skor = 0;
let kalan = 0;
let durum = "oynuyor";    // "oynuyor" | "kazandi" | "kaybetti"
let OTO = false;          // otomatik pilot; Rust açar (`set_global`)

let tuglalar = #{};       // `${id}` -> #{ x, y }
let top = ();
let raket = ();
let raket_x = 0.0;
let kuruldu = false;

fn kutu(ad, x, y, hx, hy, r, g, b) {
    let id = entity::create(ad, x, y, 0.0);
    entity::set_mesh(id, "standard_cube");
    entity::set_scale(id, hx, hy, 0.4);
    entity::set_color(id, r, g, b);
    physics::add_box_collider(id, hx, hy, 0.4);
    physics::set_material(id, 0.0, 1.0);   // kaygan ve tam sekmeli
    id
}

fn kur() {
    let w = GENISLIK / 2.0;
    kutu("duvar", -w - 0.25, TAVAN / 2.0, 0.25, TAVAN / 2.0 + 0.5, 0.3, 0.3, 0.35);
    kutu("duvar", w + 0.25, TAVAN / 2.0, 0.25, TAVAN / 2.0 + 0.5, 0.3, 0.3, 0.35);
    kutu("duvar", 0.0, TAVAN + 0.25, w + 0.5, 0.25, 0.3, 0.3, 0.35);
    let tx = GENISLIK / SUTUN;
    for s in 0..SIRA {
        for c in 0..SUTUN {
            let x = -w + tx * (c + 0.5);
            let y = TAVAN - 1.5 - s * 0.6;
            let kirmizi = 0.9 - 0.15 * s;
            let yesil = 0.35 + 0.1 * s;
            let id = kutu("tugla", x, y, tx / 2.0 - 0.06, 0.25, kirmizi, yesil, 0.2);
            this.tuglalar[`${id}`] = #{ x: x, y: y };
            this.kalan += 1;
        }
    }
    this.raket = kutu("raket", 0.0, RAKET_Y, RAKET_YARI, 0.15, 0.2, 0.6, 0.9);
    let top = entity::create("top", 0.0, RAKET_Y + 0.6, 0.0);
    entity::set_mesh(top, "sphere");
    entity::set_scale(top, TOP_R, TOP_R, TOP_R);
    entity::set_color(top, 0.95, 0.95, 0.95);
    physics::add_sphere_collider(top, TOP_R);
    physics::set_material(top, 0.0, 1.0);
    physics::add_rigidbody(top, 1.0, false);
    entity::set_velocity(top, HIZ * 0.45, HIZ * 0.89, 0.0);
    this.top = top;
    this.kuruldu = true;
}

fn isaret(v, yedek) {
    if v > 0.0 { 1.0 } else if v < 0.0 { -1.0 } else { yedek }
}

// Topun hızı sabit, yönü iki sınırın içinde. `yon` () ise fizikten okunan hız.
fn hizi_tut(yon) {
    let top = this.top;
    let v = if yon == () { entity::get_velocity(top) } else { yon };
    let vx = v.x;
    let vy = v.y;
    let n = sqrt(vx * vx + vy * vy);
    if n < 0.001 {
        vx = 0.4;
        vy = 1.0;
        n = sqrt(1.16);
    }
    vx /= n;
    vy /= n;
    // Dikey tam sıfırken merkeze doğru, ki duvardan uzaklaşsın.
    let sx = isaret(vx, if entity::get_position(top).x > 0.0 { -1.0 } else { 1.0 });
    let sy = isaret(vy, 1.0);
    if vy.abs() < MIN_DIKEY {
        vy = sy * MIN_DIKEY;
        vx = sx * sqrt(1.0 - vy * vy);
    } else if vx.abs() < MIN_YATAY {
        vx = sx * MIN_YATAY;
        vy = sy * sqrt(1.0 - vx * vx);
    }
    entity::set_velocity(top, vx * HIZ, vy * HIZ, 0.0);
}

// Otomatik pilotun hedefi: kalan en alttaki tuğla, eşitse topa en yakını.
fn hedef_tugla(x) {
    let en = ();
    for t in this.tuglalar.values() {
        if en == () || t.y < en.y - 0.001
            || ((t.y - en.y).abs() < 0.001 && (t.x - x).abs() < (en.x - x).abs())
        {
            en = t;
        }
    }
    en
}

fn raketi_sur(dt) {
    let hedef = this.raket_x;
    if this.OTO {
        // İnen topu raketin öyle bir noktasıyla karşıla ki çıkış açısı hedef tuğlaya baksın.
        let p = entity::get_position(this.top);
        let v = entity::get_velocity(this.top);
        hedef = p.x;
        let t = this.hedef_tugla(p.x);
        if t != () && v.y < 0.0 {
            let aci = atan(t.x - p.x, t.y - RAKET_Y);
            let o = clamp(aci / RAKET_ACI, -0.85, 0.85);
            hedef = p.x - o * RAKET_YARI;
        }
    } else {
        if input::is_pressed("left") || input::is_pressed("a") { hedef = this.raket_x - 9.0 * dt; }
        if input::is_pressed("right") || input::is_pressed("d") { hedef = this.raket_x + 9.0 * dt; }
    }
    let sinir = GENISLIK / 2.0 - RAKET_YARI;
    this.raket_x = clamp(hedef, -sinir, sinir);
    entity::set_position(this.raket, this.raket_x, RAKET_Y, 0.0);
}

fn on_update(ctx) {
    if !this.kuruldu {
        this.kur();
        return;
    }
    if this.durum != "oynuyor" { return; }

    // Bu kareden önceki her fizik adımının çarpışmaları, her biri bir kez.
    let yon = ();
    let top = this.top;
    for ev in physics::collisions() {
        if ev.status != "enter" { continue; }
        let diger = if ev.entity_a == top {
            ev.entity_b
        } else if ev.entity_b == top {
            ev.entity_a
        } else {
            continue;
        };
        let k = `${diger}`;
        if k in this.tuglalar {
            this.tuglalar.remove(k);
            entity::destroy(diger);
            this.skor += 1;
            this.kalan -= 1;
        } else if diger == this.raket {
            // Çıkış açısı, topun rakete değdiği yerden.
            let o = (entity::get_position(top).x - this.raket_x) / RAKET_YARI;
            let aci = clamp(o, -1.0, 1.0) * RAKET_ACI;
            yon = vec3(sin(aci), cos(aci), 0.0);
        }
    }

    this.raketi_sur(ctx.dt);
    this.hizi_tut(yon);

    if entity::get_position(top).y < -1.0 { this.durum = "kaybetti"; }
    if this.kalan == 0 { this.durum = "kazandi"; }
}
