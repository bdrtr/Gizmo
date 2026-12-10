// Yılan: oyunun tamamı burada, Rhai'de — kuralları, tahtası, ışığı, kamerası ve ekrandaki yazılar.
// Rust tarafı yalnız bu betiği yükler ve her kare motorun oyun döngüsünü (`PlayLoop`) çalıştırır.
//
// Izgara 16 × 16, hücre 1 m; yılan her `ADIM` saniyede bir hücre ilerler.

const N = 16;
const ADIM = 0.14;

// Dışarıdan okunan durum (`yilan --test` bunlara bakar).
let skor = 0;
let durum = "oynuyor";   // "oynuyor" | "bitti"
let OTO = false;         // sınama kipi: kendi kendine oynar; Rust açar (`set_global`)

let hud = ();            // ekrandaki yazılar: sol üstte skor, ortada bitiş
let afis = ();
let yazilan = #{ hud: (), afis: () };   // en son yazılan, aynısını her kare yeniden yazmamak için

let yilan = [];          // [#{ x, z, id }, ...] baş önde
let yon = #{ x: 1, z: 0 };
let sonraki_yon = #{ x: 1, z: 0 };
let yem = ();            // #{ x, z, id }
let tohum = 12345;
let birikim = 0.0;
let kuruldu = false;

// Tahta, ışık, kamera ve yazılar — bir kez, ilk karede (yüklenirken dünya henüz elde değil).
fn sahne() {
    let tahta = entity::create("tahta", 0.0, -0.05, 0.0);
    entity::set_mesh(tahta, "standard_cube");
    entity::set_scale(tahta, N / 2.0, 0.05, N / 2.0);
    entity::set_color(tahta, 0.025, 0.048, 0.080);   // #2C3E50, doğrusal

    let gunes = entity::create("gunes", 0.0, 0.0, 0.0);
    light::sun(gunes, 1.0, 0.97, 0.92, 1.8);
    entity::look_at(gunes, -0.18, -0.89, -0.42);        // tepeden, biraz önden ve soldan

    let kamera = entity::create("kamera", 0.0, 17.0, 7.0);
    camera::add(kamera);
    entity::look_at(kamera, 0.0, 0.0, 0.0);              // tahtanın ortasına

    this.hud = entity::create("hud", 0.0, 0.0, 0.0);
    ui::text(this.hud, "", 22, 0, 0, 16, 16);             // sol üst köşe, 16 px içeride
    this.afis = entity::create("afis", 0.0, 0.0, 0.0);
    ui::text(this.afis, "", 44, 0.5, 0.3);                // ortada, %30 aşağıda
}

// Yazılar: yalnız değiştiklerinde.
fn yazilar() {
    let hud = "skor " + this.skor + "\noklar / WASD: dön";
    let afis = if this.durum == "bitti" { "Bitti!\nR ya da boşluk: yeniden" } else { "" };
    if this.yazilan.hud != hud {
        ui::set_text(this.hud, hud);
        this.yazilan.hud = hud;
    }
    if this.yazilan.afis != afis {
        ui::set_text(this.afis, afis);
        this.yazilan.afis = afis;
    }
}

fn konum(x, z) {
    vec3(x - N / 2 + 0.5, 0.5, z - N / 2 + 0.5)
}

fn parca(x, z, bas) {
    let id = entity::create("yilan", konum(x, z));
    entity::set_mesh(id, "standard_cube");
    entity::set_scale(id, 0.45, 0.45, 0.45);
    if bas {
        entity::set_color(id, 0.95, 0.75, 0.10);
    } else {
        entity::set_color(id, 0.20, 0.70, 0.25);
    }
    #{ x: x, z: z, id: id }
}

fn dolu(x, z) {
    for p in this.yilan {
        if p.x == x && p.z == z { return true; }
    }
    false
}

fn yem_koy() {
    // Rastgele boş bir hücre; deterministik olsun diye kendi üretecimiz.
    for deneme in 0..400 {
        this.tohum = (this.tohum * 1103515245 + 12345) % 2147483648;
        let x = this.tohum % N;
        this.tohum = (this.tohum * 1103515245 + 12345) % 2147483648;
        let z = this.tohum % N;
        if !this.dolu(x, z) {
            let id = entity::create("yem", konum(x, z));
            entity::set_mesh(id, "sphere");
            entity::set_scale(id, 0.35, 0.35, 0.35);
            entity::set_color(id, 0.90, 0.15, 0.15);
            this.yem = #{ x: x, z: z, id: id };
            return;
        }
    }
}

fn temizle() {
    for p in this.yilan { entity::destroy(p.id); }
    this.yilan = [];
    if this.yem != () { entity::destroy(this.yem.id); }
    this.yem = ();
}

fn basla() {
    this.temizle();
    this.tohum = 12345;
    this.skor = 0;
    this.durum = "oynuyor";
    this.yon = #{ x: 1, z: 0 };
    this.sonraki_yon = #{ x: 1, z: 0 };
    for i in 0..3 {
        this.yilan.push(parca(5 - i, 8, i == 0));
    }
    this.yem_koy();
}

// Girdi: ok tuşları / WASD; ters yöne dönülmez.
fn girdi() {
    let istek = ();
    if input::is_just_pressed("up") || input::is_just_pressed("w") { istek = #{ x: 0, z: -1 }; }
    if input::is_just_pressed("down") || input::is_just_pressed("s") { istek = #{ x: 0, z: 1 }; }
    if input::is_just_pressed("left") || input::is_just_pressed("a") { istek = #{ x: -1, z: 0 }; }
    if input::is_just_pressed("right") || input::is_just_pressed("d") { istek = #{ x: 1, z: 0 }; }
    if istek != () && !(istek.x == -this.yon.x && istek.z == -this.yon.z) {
        this.sonraki_yon = istek;
    }
}

// Sınama kipi: yemin olduğu yöne, kendine çarpmadan dön.
fn oto() {
    let bas = this.yilan[0];
    let adaylar = [#{ x: 1, z: 0 }, #{ x: -1, z: 0 }, #{ x: 0, z: 1 }, #{ x: 0, z: -1 }];
    let en_iyi = ();
    let en_iyi_d = 1_000_000_000;
    for a in adaylar {
        let nx = bas.x + a.x;
        let nz = bas.z + a.z;
        let ters = a.x == -this.yon.x && a.z == -this.yon.z;
        if !ters && nx >= 0 && nx < N && nz >= 0 && nz < N && !this.dolu(nx, nz) {
            let d = (nx - this.yem.x).abs() + (nz - this.yem.z).abs();
            if d < en_iyi_d {
                en_iyi = a;
                en_iyi_d = d;
            }
        }
    }
    if en_iyi != () { this.sonraki_yon = en_iyi; }
}

fn adim() {
    this.yon = this.sonraki_yon;
    let bas = this.yilan[0];
    let nx = bas.x + this.yon.x;
    let nz = bas.z + this.yon.z;
    if nx < 0 || nx >= N || nz < 0 || nz >= N || this.dolu(nx, nz) {
        this.durum = "bitti";
        return;
    }
    // Eski baş gövde rengine döner, yeni baş önde doğar.
    entity::set_color(bas.id, 0.20, 0.70, 0.25);
    this.yilan.insert(0, parca(nx, nz, true));
    if this.yem != () && nx == this.yem.x && nz == this.yem.z {
        this.skor += 1;
        entity::destroy(this.yem.id);
        this.yem = ();
        this.yem_koy();
    } else {
        let kuyruk = this.yilan.pop();
        entity::destroy(kuyruk.id);
    }
}

fn on_update(ctx) {
    if !this.kuruldu {
        this.sahne();
        this.basla();
        this.kuruldu = true;
    } else if this.durum == "bitti" {
        if input::is_just_pressed("r") || input::is_just_pressed("space") { this.basla(); }
    } else {
        this.girdi();
        if this.OTO { this.oto(); }
        this.birikim += ctx.dt;
        while this.birikim >= ADIM && this.durum == "oynuyor" {
            this.birikim -= ADIM;
            if this.OTO { this.oto(); }
            this.adim();
        }
    }
    this.yazilar();
}
