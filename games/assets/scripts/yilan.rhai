// Yılan: oyunun tamamı burada, Rhai'de — kuralları, tahtası, ışığı, kamerası ve ekrandaki yazılar.
// Rust tarafı yalnız bu betiği yükler ve her kare motorun oyun döngüsünü (`PlayLoop`) çalıştırır.
//
// Izgara 16 × 16, hücre 1 m; yılan her `ADIM` saniyede bir hücre ilerler.
// Aynı betik masaüstünde ve tarayıcıda (telefonda parmakla) oynanıyor. Y'ye (telefonda ekrana)
// dokununca yapay zekâ devralır, bir yön verince yılan yine senindir: dosyanın sonundaki bölüm.

const N = 16;
const KARE = 256;            // N × N, tahtanın hücre sayısı
const ADIM = 0.14;
const UZAKLIK = 18.385;      // kameranın tahtanın ortasına uzaklığı: |(0, 17, 7)|
const YARIM_ACI = 0.57735;   // tan(60° / 2), kameranın dikey görüş açısının yarısı
const KAYDIRMA = 0.04;       // dönüş sayılan sürükleme, pencerenin dar kenarına oranla

// Dışarıdan okunan durum (`yilan --test` bunlara bakar).
let skor = 0;
let durum = "oynuyor";   // "oynuyor" | "bitti" | "kazandi" (tahta doldu)
let OTO = false;         // yapay zekâ oynuyor; Rust da açabilir (`set_global`)

let kamera = ();
let uzaklik = 0.0;       // kameranın şu anki uzaklığı (`kadraj`)
let parmak = ();         // #{ id, x, y, dokunus }: yön veren parmak, son dönüşten beri nereden
                         // sürüklendiği, ve kalkarsa bir dokunuş sayılır mı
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

// Yapay zekânın aklındakiler (dosyanın sonu). Hücre burada tek sayı: z · N + x.
let turlar = [];         // tahtayı dolaşan kapalı tur, sekiz duruşuyla: hücre → turdaki sırası
let tur = 0;             // şu an hangisine göre düşünüyor
let komsular = [];       // hücre → yanındaki hücreler
let plan = [];           // yeme giden yolun kalanı, sıradaki hücre sonda
let plan_bekle = 0;      // en kısa yolu yeniden aramaya kalan adım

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
    let ipucu = if this.OTO {
        "yapay zekâ oynuyor\n" + if this.dokunmatik { "kaydır: sen oyna" } else { "yön tuşu: sen oyna" }
    } else if this.dokunmatik {
        "kaydır: dön\ndokun: yapay zekâ"
    } else {
        "oklar / WASD: dön\nY: yapay zekâ"
    };
    let hud = "skor " + this.skor + "\n" + ipucu;
    let afis = if this.durum == "oynuyor" {
        ""
    } else {
        (if this.durum == "kazandi" { "Tahta doldu!" } else { "Bitti!" })
            + if this.dokunmatik { "\ndokun: yeniden" } else { "\nR ya da boşluk: yeniden" }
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

// Yem boş hücrelerden birine, rastgele; boş hücre kalmadıysa oyun kazanılmıştır. Üreteç kendimizin,
// deterministik olsun diye. Sayının üst bitleri alınır: böyle bir üretecin alt bitleri kısa bir
// döngüde döner, ve onlarla seçilince yem 256 hücrenin yalnız 8'ine düşüyordu.
fn yem_koy() {
    let dolu = [];
    dolu.pad(KARE, false);
    for p in this.yilan { dolu[p.z * N + p.x] = true; }
    let bos = [];
    for h in 0..KARE {
        if !dolu[h] { bos.push(h); }
    }
    if bos.is_empty() { this.durum = "kazandi"; return; }
    this.tohum = (this.tohum * 1103515245 + 12345) % 2147483648;
    let h = bos[this.tohum / 65536 % bos.len()];
    let x = h % N;
    let z = h / N;
    let id = entity::create("yem", konum(x, z));
    entity::set_mesh(id, "sphere");
    entity::set_scale(id, 0.35, 0.35, 0.35);
    entity::set_color(id, 0.90, 0.15, 0.15);
    this.yem = #{ x: x, z: z, id: id };
}

fn temizle() {
    for p in this.yilan { entity::destroy(p.id); }
    this.yilan = [];
    if this.yem != () { entity::destroy(this.yem.id); }
    this.yem = ();
}

fn basla() {
    this.temizle();
    this.plan = [];
    this.plan_bekle = 0;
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

// Ters yöne dönülmez. Yön veren oyuncudur: yapay zekâ oynuyorsa yılanı ona bırakır.
fn don(x, z) {
    if this.OTO { this.oynat(false); }
    if !(x == -this.yon.x && z == -this.yon.z) { this.sonraki_yon = #{ x: x, z: z }; }
}

// Girdi: ok tuşları / WASD ya da parmakla kaydırma; Y ya da bir dokunuş yapay zekâyı açar, kapar.
fn girdi() {
    if input::is_just_pressed("up") || input::is_just_pressed("w") { this.tus(0, -1); }
    if input::is_just_pressed("down") || input::is_just_pressed("s") { this.tus(0, 1); }
    if input::is_just_pressed("left") || input::is_just_pressed("a") { this.tus(-1, 0); }
    if input::is_just_pressed("right") || input::is_just_pressed("d") { this.tus(1, 0); }
    if input::is_just_pressed("y") {
        this.dokunmatik = false;
        this.oynat(!this.OTO);
    }
    this.kaydirma();
}

fn tus(x, z) {
    this.dokunmatik = false;
    this.don(x, z);
}

// Parmak `KAYDIRMA` kadar sürüklenince yılan o yana döner — kalkması beklenmez, ve aynı parmak
// kalkmadan yeniden yön verebilir: her dönüşten sonra yol oradan ölçülür. Sürüklenmeden kalkan
// parmak bir dokunuştur; oyunu yeniden başlatan parmak değil, o bu oyun başlamadan inmişti.
fn kaydirma() {
    let parmaklar = input::touches();
    if parmaklar.is_empty() { this.parmak = (); return; }
    this.dokunmatik = true;
    let t = parmaklar[0];
    if this.parmak == () || this.parmak.id != t.id || t.just_started {
        this.parmak = #{ id: t.id, x: t.start_x, y: t.start_y, dokunus: t.just_started };
    }
    let pencere = ui::window_size();
    let dar = if pencere.width < pencere.height { pencere.width } else { pencere.height };
    let dx = t.x - this.parmak.x;
    let dy = t.y - this.parmak.y;
    if dx.abs() > dar * KAYDIRMA / 2 || dy.abs() > dar * KAYDIRMA / 2 { this.parmak.dokunus = false; }
    if t.just_ended && this.parmak.dokunus { this.oynat(!this.OTO); }
    if dx.abs() < dar * KAYDIRMA && dy.abs() < dar * KAYDIRMA { return; }
    if dx.abs() > dy.abs() {
        this.don(if dx > 0.0 { 1 } else { -1 }, 0);
    } else {
        this.don(0, if dy > 0.0 { 1 } else { -1 });
    }
    this.parmak.x = t.x;
    this.parmak.y = t.y;
}

// Bitince yeniden: R, boşluk ya da bir dokunuş — Y ile de, yapay zekâ oynasın diye. Yılanı çarptıran kaydırmanın ardından gelen parmak
// skoru görmeden baştan başlatmasın diye dokunuş yarım saniye bekletilir.
fn yeniden(dt) {
    this.bekleme += dt;
    let dokundu = input::touches().some(|t| t.just_started) && this.bekleme > 0.5;
    if dokundu { this.dokunmatik = true; }
    if input::is_just_pressed("y") {
        this.OTO = true;
        this.basla();
    } else if dokundu || input::is_just_pressed("r") || input::is_just_pressed("space") { this.basla(); }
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
    } else if this.durum != "oynuyor" {
        this.yeniden(ctx.dt);
    } else {
        this.girdi();
        this.birikim += ctx.dt;
        while this.birikim >= ADIM && this.durum == "oynuyor" {
            this.birikim -= ADIM;
            if this.OTO { this.dusun(); }
            this.adim();
        }
    }
    this.kadraj();
    this.yazilar();
    this.kare_hizi();
}

// ── Yapay zekâ ───────────────────────────────────────────────────────────────────────────────────
//
// Tahtanın her hücresinden bir kez geçip başladığı yere dönen kapalı bir tur var. Yılan turu izlerse
// kuyruğu hep önünden çekilir ve sonunda tahta dolar — ama her yem için bütün tahtayı dolaşır. O
// yüzden kestirmeden gider, ve bir kestirmeye ancak ardından tura dönebilecekse girer:
//
//  1. Yeme en kısa yol (`en_kisa_yol`). Yedikten sonraki gövde turu rahatça izleyebiliyorsa yürünür.
//  2. Yoksa komşulardan, turu oradan rahatça izleyebildiği ve yeme tur boyunca en yakın olanı.
//
// "Rahatça"yı `pay` ölçer. İkinci kural yeme olan uzaklığı her adımda azaltır, yani boşa dönmez.

// Yılanı yapay zekâya ver ya da geri al.
fn oynat(yapay_zeka) {
    this.OTO = yapay_zeka;
    this.plan = [];
    this.plan_bekle = 0;
}

// Tur bir tarak: sol kenardan aşağı, sonra sıra sıra sağa ve sola, yukarı. Sekiz duruşu tahtanın
// çevrilmiş ve aynalanmışları; yılanın biçimi birine uymazsa ötekine uyabilir.
fn turlari_kur() {
    for durus in 0..8 {
        let tur = [];
        for h in 0..KARE {
            let x = if durus % 2 == 0 { h % N } else { N - 1 - h % N };
            let z = if durus / 2 % 2 == 0 { h / N } else { N - 1 - h / N };
            if durus >= 4 {
                let eski = x;
                x = z;
                z = eski;
            }
            let sira = N - 1 - z;
            tur.push(if x == 0 {
                z
            } else {
                N + sira * (N - 1) + if sira % 2 == 0 { x - 1 } else { N - 1 - x }
            });
        }
        this.turlar.push(tur);
    }
    for h in 0..KARE {
        let yan = [];
        if h % N < N - 1 { yan.push(h + 1); }
        if h % N > 0 { yan.push(h - 1); }
        if h / N < N - 1 { yan.push(h + N); }
        if h / N > 0 { yan.push(h - N); }
        this.komsular.push(yan);
    }
}

// Bu gövde (baş önde) bundan sonra turu izlerse, en dar yerde kaç adım payı kalır? Eksiyse çarpar.
// Baştan `i` parça gerideki hücre `boy - i + 1` adımda boşalır, baş oraya turda `k` adımda varır;
// yolda yenecek yem kuyruğu bir adım bekletir (`yem` -1: tahtada yem yok, yeri daha belli değil).
// Gövde turda aralıksızsa önünde yalnız boş hücre vardır: çarpacağı bir yer yok. Pay `sinir`in altına
// inince sayım biter: sorana o kadarı yeter.
fn pay(govde, yem, tur, sinir) {
    let boy = govde.len();
    let bas = tur[govde[0]];
    let yeme = if yem < 0 { KARE } else { (tur[yem] - bas + KARE) % KARE };
    let en_az = KARE;
    let araliksiz = true;
    for i in 1..boy {
        let k = (tur[govde[i]] - bas + KARE) % KARE;
        if k != KARE - i { araliksiz = false; }
        let p = k - (boy - i + 1);
        if yeme < k { p -= 1; }
        if p < en_az {
            en_az = p;
            if p < sinir && !araliksiz { return p; }
        }
    }
    if araliksiz { KARE } else { en_az }
}

// Yeme en kısa yol, son hücresi (yem) başta; yol yoksa boş. Gövdenin bir hücresi, yılan oraya varana
// dek kuyruk çekilmiş olacaksa açık sayılır.
fn en_kisa_yol(govde, yem) {
    let boy = govde.len();
    let acilir = [];
    acilir.pad(KARE, 0);
    for i in 0..boy { acilir[govde[i]] = boy - i + 1; }
    let nereden = [];
    nereden.pad(KARE, -1);
    nereden[govde[0]] = govde[0];
    let uc = [govde[0]];
    let adim = 0;
    while !uc.is_empty() {
        adim += 1;
        let yeni = [];
        for h in uc {
            for c in this.komsular[h] {
                if nereden[c] >= 0 || adim < acilir[c] { continue; }
                nereden[c] = h;
                yeni.push(c);
            }
        }
        if nereden[yem] >= 0 {
            let yol = [];
            let c = yem;
            while c != govde[0] {
                yol.push(c);
                c = nereden[c];
            }
            return yol;
        }
        uc = yeni;
    }
    []
}

// Sıradaki adımın yönünü seçer; her adımdan önce bir kez.
fn dusun() {
    if this.turlar.is_empty() { this.turlari_kur(); }
    let govde = [];
    for p in this.yilan { govde.push(p.z * N + p.x); }
    let yem = this.yem.z * N + this.yem.x;
    // Yolda yeni yemler çıkar, ve her biri kuyruğu bekletir: uzun yılana daha çok pay.
    let istenen = 3 + (govde.len() + 1) / 4;

    if this.plan.is_empty() {
        this.plan_bekle -= 1;
        if this.plan_bekle <= 0 {
            this.plan_bekle = 4;
            let yol = this.en_kisa_yol(govde, yem);
            if !yol.is_empty() {
                let sonra = yol + govde;
                sonra.truncate(govde.len() + 1);
                for i in 0..8 {
                    let t = (this.tur + i) % 8;
                    if pay(sonra, -1, this.turlar[t], istenen) >= istenen {
                        this.tur = t;
                        this.plan = yol;
                        break;
                    }
                }
            }
        }
    }

    let hedef = ();
    if !this.plan.is_empty() {
        hedef = this.plan.pop();
        if this.plan.is_empty() { this.plan_bekle = 0; }    // yem yenince hemen yenisine bak
    } else {
        let en_iyi = #{ pay: -1_000_000, yeme: 0 };
        let ilk = this.tur;
        for i in 0..8 {
            let t = (ilk + i) % 8;
            let tur = this.turlar[t];
            for c in this.komsular[govde[0]] {
                if govde.contains(c) { continue; }
                let sonra = [c] + govde;
                if c != yem { sonra.pop(); }
                let p = pay(sonra, if c == yem { -1 } else { yem }, tur, en_iyi.pay);
                if p > istenen { p = istenen; }
                let yeme = (tur[yem] - tur[c] + KARE) % KARE;
                if p > en_iyi.pay || (p == en_iyi.pay && yeme < en_iyi.yeme) {
                    en_iyi = #{ pay: p, yeme: yeme };
                    hedef = c;
                    this.tur = t;
                }
            }
            if en_iyi.pay >= 0 { break; }     // güvenli bir hamle varken öteki duruşlara bakılmaz
        }
    }
    if hedef == () { return; }                // dört yanı kapalı
    this.sonraki_yon = #{ x: hedef % N - govde[0] % N, z: hedef / N - govde[0] / N };
}
