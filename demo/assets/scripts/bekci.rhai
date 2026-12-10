// Bekçi: iki nokta arasında, x ekseninde devriye gezer.
//
// Bütün bekçiler bu tek dosyayı paylaşır: betikler yola göre bir kez yüklenir, durumları ortaktır.
// Her bekçinin kendi değerleri (`props`: ax, bx, z, hiz) sahneden gelir; kendi durumu (yönü)
// kimliğiyle anahtarlanmış bir haritada durur — ortak tek bir değer, bütün bekçileri birlikte
// döndürürdü.

let bekciler = 0;     // on_init kaç kez çalıştı (Rust okur)
let yon = #{};        // `${id}` -> 1 | -1

fn on_init(id, props) {
    this.bekciler += 1;
    this.yon[`${id}`] = 1;
    // Hızlı bekçi daha kırmızı.
    let k = min(1.0, props.hiz / 3.0);
    entity::set_color(id, 0.5 + 0.5 * k, 0.25 * (1.0 - k), 0.15);
}

fn on_entity_update(id, dt, props) {
    let d = this.yon[`${id}`];
    // on_init çalışmadıysa bekçi kıpırdamaz.
    if d == () { return; }
    let x = entity::get_position(id).x + d * props.hiz * dt;
    if x >= props.bx {
        x = props.bx;
        this.yon[`${id}`] = -1;
    } else if x <= props.ax {
        x = props.ax;
        this.yon[`${id}`] = 1;
    }
    entity::set_position(id, x, 0.6, props.z);
}
