// Yılan: oyunun tamamı burada, Rhai'de — kuralları, tahtası, ışığı, kamerası ve ekrandaki yazılar.
// Rust tarafı yalnız bu betiği yükler ve her kare motorun oyun döngüsünü (`PlayLoop`) çalıştırır.
//
// Izgara 16 × 16, hücre 1 m; yılan her `ADIM` saniyede bir hücre ilerler.
// Aynı betik masaüstünde ve tarayıcıda (telefonda parmakla) oynanıyor.

const N = 16;
const ADIM = 0.14;
const UZAKLIK = 18.385;      // kameranın tahtanın ortasına uzaklığı: |(0, 17, 7)|
const YARIM_ACI = 0.57735;   // tan(60° / 2), kameranın dikey görüş açısının yarısı
const KAYDIRMA = 0.04;       // dönüş sayılan sürükleme, pencerenin dar kenarına oranla

// Dışarıdan okunan durum (`yilan --test` bunlara bakar).
let skor = 0;
let durum = "oynuyor";   // "oynuyor" | "bitti"
let OTO = false;         // sınama kipi: kendi kendine oynar; Rust açar (`set_global`)

let kamera = ();
let uzaklik = 0.0;       // kameranın şu anki uzaklığı (`kadraj`)
let parmak = ();         // #{ id, x, y }: yön veren parmak ve son dönüşten beri nereden sürüklendiği
let dokunmatik = false;  // yazılar parmağa mı klavyeye mi göre: son kullanılan hangisiyse
let bekleme = 0.0;       // bitişten beri geçen süre, saniye

let hud = ();            // ekrandaki yazılar: sol üstte skor, ortada bitiş
let afis = ();
let yazilan = #{ hud: (), afis: () };   // en son yazılan, aynısını her kare yeniden yazmamak için
let fps = ();            // sağ üstte kare hızı, ve son yazılışından beri sayılan kareler
let sayac = #{ kare: 0, sure: 0.0 };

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

    this.kamera = entity::create("kamera", 0.0, 17.0, 7.0);
    camera::add(this.kamera);
    entity::look_at(this.kamera, 0.0, 0.0, 0.0);         // tahtanın ortasına

    this.hud = entity::create("hud", 0.0, 0.0, 0.0);
    ui::text(this.hud, "", 22, 0, 0, 16, 16);             // sol üst köşe, 16 px içeride
    this.afis = entity::create("afis", 0.0, 0.0, 0.0);
    ui::text(this.afis, "", 36, 0.5, 0.2);                // ortada, beşte bir aşağıda
    this.fps = entity::create("fps", 0.0, 0.0, 0.0);
    ui::text(this.fps, "", 22, 1, 0, -16, 16);            // sağ üst köşe, 16 px içeride
}

// Dar pencerede (dikey telefon) tahtanın yanları kesilmesin diye kamera geri çekilir. En dar yer
// tahtanın kameraya yakın kenarı: ortadan 8 m önde, yani bakış yönünde 8 · 7 / 18,385 = 3,05 m
// daha yakın.
fn kadraj() {
    let pencere = ui::window_size();
    if pencere.width <= 0.0 || pencere.height <= 0.0 { return; }
    let oran = pencere.width / pencere.height;
    let uzaklik = 3.05 + (N / 2 + 0.5) / (YARIM_ACI * oran);
    if uzaklik < UZAKLIK { uzaklik = UZAKLIK; }
    if uzaklik != this.uzaklik {
        this.uzaklik = uzaklik;
        if oran < 0.7 { this.dokunmatik = true; }     // telefon kadar dar; yarım ekranlık pencere değil
        entity::set_position(this.kamera, vec3(0, 17, 7) * (uzaklik / UZAKLIK));
    }
}

// Yazılar: yalnız değiştiklerinde.
fn yazilar() {
    let hud = "skor " + this.skor + if this.dokunmatik { "\nkaydır: dön" } else { "\noklar / WASD: dön" };
    let afis = if this.durum != "bitti" {
        ""
    } else if this.dokunmatik {
        "Bitti!\ndokun: yeniden"
    } else {
        "Bitti!\nR ya da boşluk: yeniden"
    };
    if this.yazilan.hud != hud {
        ui::set_text(this.hud, hud);
        this.yazilan.hud = hud;
    }
    if this.yazilan.afis != afis {
        ui::set_text(this.afis, afis);
        this.yazilan.afis = afis;
    }
}

// Kare hızı: yarım saniyede bir, o yarım saniyenin ortalaması — her karenin kendininki okunamayacak
// kadar oynar. Karenin süresi `1 / time::fps()`; `dt` değil, çünkü o 50 ms'de kesik geliyor ve sayaç
// 20'nin altını hiç gösteremezdi.
fn kare_hizi() {
    this.sayac.kare += 1;
    this.sayac.sure += 1.0 / time::fps();
    if this.sayac.sure < 0.5 { return; }
    ui::set_text(this.fps, "" + (this.sayac.kare / this.sayac.sure).round().to_int() + " fps");
    this.sayac = #{ kare: 0, sure: 0.0 };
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
    this.bekleme = 0.0;
    this.birikim = 0.0;
    this.yon = #{ x: 1, z: 0 };
    this.sonraki_yon = #{ x: 1, z: 0 };
    for i in 0..3 {
        this.yilan.push(parca(5 - i, 8, i == 0));
    }
    this.yem_koy();
}

// Ters yöne dönülmez.
fn don(x, z) {
    if !(x == -this.yon.x && z == -this.yon.z) { this.sonraki_yon = #{ x: x, z: z }; }
}

// Girdi: ok tuşları / WASD, ya da parmakla kaydırma.
fn girdi() {
    if input::is_just_pressed("up") || input::is_just_pressed("w") { this.tus(0, -1); }
    if input::is_just_pressed("down") || input::is_just_pressed("s") { this.tus(0, 1); }
    if input::is_just_pressed("left") || input::is_just_pressed("a") { this.tus(-1, 0); }
    if input::is_just_pressed("right") || input::is_just_pressed("d") { this.tus(1, 0); }
    this.kaydirma();
}

fn tus(x, z) {
    this.dokunmatik = false;
    this.don(x, z);
}

// Parmak `KAYDIRMA` kadar sürüklenince yılan o yana döner — kalkması beklenmez, ve aynı parmak
// kalkmadan yeniden yön verebilir: her dönüşten sonra yol oradan ölçülür.
fn kaydirma() {
    let parmaklar = input::touches();
    if parmaklar.is_empty() { this.parmak = (); return; }
    this.dokunmatik = true;
    let t = parmaklar[0];
    if this.parmak == () || this.parmak.id != t.id || t.just_started {
        this.parmak = #{ id: t.id, x: t.start_x, y: t.start_y };
    }
    let pencere = ui::window_size();
    let dar = if pencere.width < pencere.height { pencere.width } else { pencere.height };
    let dx = t.x - this.parmak.x;
    let dy = t.y - this.parmak.y;
    if dx.abs() < dar * KAYDIRMA && dy.abs() < dar * KAYDIRMA { return; }
    if dx.abs() > dy.abs() {
        this.don(if dx > 0.0 { 1 } else { -1 }, 0);
    } else {
        this.don(0, if dy > 0.0 { 1 } else { -1 });
    }
    this.parmak.x = t.x;
    this.parmak.y = t.y;
}

// Bitince yeniden: R, boşluk ya da bir dokunuş. Yılanı çarptıran kaydırmanın ardından gelen parmak
// skoru görmeden baştan başlatmasın diye dokunuş yarım saniye bekletilir.
fn yeniden(dt) {
    this.bekleme += dt;
    let dokundu = input::touches().some(|t| t.just_started) && this.bekleme > 0.5;
    if dokundu { this.dokunmatik = true; }
    if dokundu || input::is_just_pressed("r") || input::is_just_pressed("space") { this.basla(); }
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
        this.yeniden(ctx.dt);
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
    this.kadraj();
    this.yazilar();
    this.kare_hizi();
}
