# Motorda ne var

Bir şeyi yazmadan önce buraya bakılır. Her satır bir özellik, ortadaki sütun motordaki adı: belgesi o adın
yanındadır (`cargo doc --open`, ya da `grep -rn "pub struct Ad" crates`). `Renderer::…` ekran kartı tarafının
ayarıdır, oyunda `RenderWorld::with_settings` içinden verilir; geri kalanı dünyaya bileşen ya da kaynak olarak
konur.

Adlar sınanır (`crates/gizmo/tests/ozellikler.rs`): burada yazan bir ad motorda yoksa ya da sahneye konabilen bir
bileşen burada yoksa sınama düşer. Eksiklerin ölçülü, uzun anlatımı `CAPABILITY_GAPS.md`'de, yapılanların
sırası `ENGINE.md`'nin yol haritasındadır.

**Bölümler:** [Oyuncunun ayarları](#oyuncunun-ayarları) · [Görüntü kalitesi ve hız](#görüntü-kalitesi-ve-hız) ·
[Işık ve gölge](#işık-ve-gölge) · [Malzeme ve model](#malzeme-ve-model) · [Gök, su, hava](#gök-su-hava) ·
[Görüntü etkileri](#görüntü-etkileri) · [Parçacık, duman, sıvı](#parçacık-duman-sıvı) ·
[Kamera](#kamera) · [2B ve yazı](#2b-ve-yazı) · [Arayüz](#arayüz) · [Canlandırma](#canlandırma) ·
[Fizik](#fizik) · [Yapay zekâ](#yapay-zekâ) · [Strateji oyunu](#strateji-oyunu) · [Ses](#ses) ·
[Girdi](#girdi) · [Ağ](#ağ) · [Dünya, sahne, kayıt](#dünya-sahne-kayıt) · [Araçlar](#araçlar) ·
[Platformlar](#platformlar) · [Olmayanlar](#olmayanlar)

## Oyuncunun ayarları

| Özellik | Adı | Not |
|---|---|---|
| Hazır ayar ekranı, kaydıyla | `settings::open_screen`, `settings::start`, `Settings` | Ses, tam ekran, çözünürlük, çizim mesafesi, gölge, dil, altyazı, tuşlar; fare, klavye ve kolla gezilir |
| Çözünürlük ölçeği | `Renderer::set_render_scale` | %50–100; arayüz keskin kalır |
| Kendini ayarlayan çözünürlük | `Renderer::set_dynamic_resolution`, `DynamicResolution` | Ekran kartının süresine göre iner, çıkar |
| Çizim mesafesi, hepsi birden | `ViewDistance` | Bütün `DrawDistance`'ları çarpar; `DrawDistance`'ı olmayana etkisi yok |
| Gölge: açık/kapalı, çözünürlük, uzaklık | `Renderer::shadow_settings`, `ShadowSettings` | Oyun sürerken değişir |
| Kenar yumuşatma | `Renderer::set_smaa`, `SmaaQuality`, `FxaaQuality` | TAA masaüstünde hep vardır |
| Köşe karartması (SSAO) kalitesi | `SsaoQuality`, `SsaoState::set_quality` | 8–64 örnek; kapatmak için `SsaoState::enabled` |
| Hacimsel ışığın inceliği | `VolumetricState::set_march_divisor` | Küçük sayı ince ve pahalı |
| Ekranla eşzamanlılık ve kare sınırı | `FrameLimit` | |
| Tam ekran, hangi ekran | `WindowMode`, `WindowInfo` | `GIZMO_MONITOR=DP-1` ekranı seçer |
| Ara kare üretme | `Renderer::set_frame_generation`, `FrameGeneration` | |
| Tuş değiştirme | `ActionMap`, `Settings::rebind` | |
| Diller | `Locale`, `LocalizedText` | |
| Altyazı | `Subtitles` | |

Hazır gelmeyen: "düşük / orta / yüksek" diye tek düğmeyle hepsini ayarlayan seçim. Oyun yukarıdakilerden kendisi
kurar.

## Görüntü kalitesi ve hız

| Özellik | Adı | Not |
|---|---|---|
| Nesne başına çizim mesafesi, uzaktaki yedek model | `DrawDistance` | `with_crossfade` ile eriyerek değişir |
| Bir ağın ayrıntı basamakları | `LodGroup` | |
| Uzaktaki modelin az üçgeni | `CoarserLevel`, `Mesh::coarser` | Kendiliğinden: iskeletliler ve 20.000 köşeden büyük sabitler; sabitler güneş gölgesinde daha da az; `MeshArena` ve tarayıcı dışında |
| Kalabalık: aynı modelden binlerce | `Crowd`, `CrowdAnimation`, `CrowdFrames` | Canlandırma önceden pişer; 10.000 balık (50.000 parça) pencerede, oyun ve çizim yan yana, 12 ms (RTX 5060'lı bilgisayar) |
| Aynı ağdan çok sayıda, varlıksız | `MeshInstances` | Çimen, çakıl |
| Uzakta resme dönüşen model | `Impostor` | |
| Arkada kalanı çizmeme | `Occluder` | Engeli oyun işaretler; kameranın görmediği yöndekiler kendiliğinden elenir |
| Canlandırmanın uzakta seyrelmesi | `SkeletonsSeen` | Kendiliğinden |
| Sıkıştırılmış dokular (BC7/BC5) | | Kendiliğinden, masaüstünde |
| Ekran kartı belleği ne kadar | `GpuMemory` | Dolarken yeni dokular küçük yüklenir |
| Dokuları ortak dizide tutma | `TexturePool` | |
| Dokunun yalnız görünen ayrıntısını tutma | `Renderer::set_texture_levels`, `TextureLevels` | Dokulardan önce açılır; masaüstünde; çalışırken diskte geçici dosya tutar |
| Yakındakinin dokusunu sonradan yükleme | `TextureStreamingSystem` | |
| Kamera başına ayrıntı | `CameraDetail` | Tam ya da sade |
| Büyük veriyi her kare karta yazma | `Uploads` | Belleği kareden kareye saklar |
| Çok varlığı tek tek ya da bütün çekirdeklerle dolaşma | `Query::lookup`, `Query::par_extend_into` | |
| Kare istatistikleri | `RenderStats`, `FrameProfiler`, `GpuTimer` | |

## Işık ve gölge

| Özellik | Adı | Not |
|---|---|---|
| Güneş | `DirectionalLight` | Dört basamaklı gölge; her basamağa yalnız kendi dilimine gölgesi düşebilenler çizilir |
| Ampul, spot, yüzey ışığı | `PointLight`, `SpotLight`, `RectLight` | Gölgeli olabilirler |
| Işığın önüne desen | `LightCookies` | |
| Pişmiş ışık | `Lightmap`, `LightmapBake`, `LightmapReceiver` | |
| Dolaylı ışık noktaları | `IrradianceVolume`, `ProbeGrid` | Pişmiş; `with_live` ile her kare ışıklara uyar, `around_camera` ile kamerayla gider (canlısı masaüstü) |
| Odaların kendi ışık noktaları | `IrradianceState::upload_rooms` | Dışarıda pişmiş; yalnız odasını aydınlatır, ortam ışığının yerine geçer |
| Yansıma noktaları | `ReflectionProbe` | |
| Ortam haritası (HDR gök) | `Renderer::set_environment_map`, `EnvironmentMap` | |
| Ayna, düz yansıma | `PlanarReflection` | |
| Ekran uzayı yansıma ve dolaylı ışık | `SsrState`, `SsgiState` | Masaüstü |
| Hacimsel ışık, ışık huzmesi | `VolumetricState` | Masaüstü |
| Mercek parlaması | `LensFlare` | |

## Malzeme ve model

| Özellik | Adı | Not |
|---|---|---|
| Ağ: küp, küre, kendi üçgenlerin | `Mesh`, `MeshData`, `MeshRenderer`, `AssetManager` | |
| Görünmez yapma | `IsHidden` | Altındakilerle birlikte |
| PBR malzeme | `Material`, `MaterialDesc`, `MaterialMaps` | |
| Yüzey kabartması (yükseklik haritası) | `MaterialMaps::with_height` | Girintiler yakından gerçekten derin görünür, çukura güneş gölgesi düşer; ağın dış çizgisi düz kalır, uzakta söner |
| glTF / GLB model | `GltfModel` | Dosya adı yeter; canlandırmasıyla gelir |
| Modeli önceden yükleme | `ModelPreloads` | |
| Kendi yüzey gölgelendiricin | `CustomMaterial`, `Renderer::add_surface_material` | |
| Düğümlerle gölgelendirici | `ShaderGraph`, `SurfaceGraph`, `Renderer::add_surface_graph` | |
| Zemin: birkaç dokunun karışımı | `GroundSurface`, `GroundLayer` | |
| Yükseklik haritalı arazi | `Terrain`, `ChunkManager` | |
| Yüzeye yapışan resim | `Decal` | |
| Cephe ardında uydurma oda | `Interior` | |
| Rüzgârda sallanma | `MeshRenderer::with_sway`, `Wind` | |
| Oyun sürerken yazılan doku | `TextureWrites` | |
| Dış çizgi | `Outlined`, `Outline` | |
| Tel çizim | `Wireframe`, `WireframeColor`, `NoWireframe`, `WireframeConfig` | |

## Gök, su, hava

| Özellik | Adı | Not |
|---|---|---|
| Atmosfer, yıldız, ay | `Sky`, `Moon` | `Renderer::sky` |
| Bulut | `Clouds` | Hacimli |
| Sis | `Fog` | |
| Deniz ve dalga | `Renderer::set_water`, `Water`, `Swell` | |
| Su altı | `Underwater` | Rengi, görüşü, neyi yuttuğu; telefonda yok |
| Tekne izi ve dalgası | `WakePoint`, `ShipWaves` | |
| Yağmur, ıslaklık | `Rainfall`, `Wetness` | Çatı altı kuru kalır |
| Savaş sisi | `FogOfWar` | |

## Görüntü etkileri

| Özellik | Adı | Not |
|---|---|---|
| Parlama, kenar kararması, renk sapması, film greni | `Renderer::bloom_intensity`, `Renderer::vignette_intensity`, `Renderer::chromatic_aberration`, `Renderer::film_grain_intensity` | |
| Kamera başına etkiler | `PostProcess` | |
| Alan derinliği | `Renderer::dof_enabled`, `Renderer::dof_focus_dist` | |
| Kendiliğinden pozlama | `Renderer::set_auto_exposure`, `AutoExposureSettings` | |
| Yerel pozlama | `Renderer::set_local_exposure` | |
| Renk düzeltme tablosu | `Renderer::set_color_lut`, `ColorLut` | |
| Ton eğrisi | `TonemapCurve` | |
| Keskinleştirme | `CasParams` | |
| Hareket bulanıklığı | `motion` | |
| Ekranı karartma, açma | `ScreenFade` | |
| Hazır görünüm | `RendererLook` | |

## Parçacık, duman, sıvı

| Özellik | Adı | Not |
|---|---|---|
| Parçacık | `ParticleEmitter` | Ekran kartında |
| Kurdele, iz | `Ribbon` | |
| Duman hacmi | `SmokeVolume` | |
| Sıvı benzetimi | `FluidSimulation`, `FluidInteractor` | Ekran kartında; cisimler suyu iter |

## Kamera

| Özellik | Adı | Not |
|---|---|---|
| Kamera, görüş açısı, dik izdüşüm | `Camera`, `ProjectionMode` | `Camera::fov` radyan |
| Sarsıntı | `CameraShake` | |
| Bölünmüş ekran | `Viewport` | |
| Dokuya çizen kamera | `CameraTarget` | Güvenlik kamerası, mini harita |
| Hangi kamera neyi görür | `RenderLayers` | |
| Birinci kişi bakışı | `FpsLook`, `FpsLookPlugin` | |
| Mini harita | `Minimap` | |

## 2B ve yazı

| Özellik | Adı | Not |
|---|---|---|
| Resim, sayfadan kare, normal haritalı ışık | `Sprite`, `SpriteAnimation`, `SpriteRegion` | |
| Karo harita | `Tilemap` | |
| 2B ışık engeli | `LightOccluder2D` | |
| Yazı: ekranda ya da dünyada | `Text`, `TextAnchor`, `TextShadow`, `TextGradient` | |
| Harf harf yazma | `Typewriter` | |

## Arayüz

| Özellik | Adı | Not |
|---|---|---|
| Kutu yerleşimi (flex, ızgara) | `Style`, `NodeBundle`, `UiPlugin` | |
| Düğme, kaydırma çubuğu, anahtar, açılır liste | `ButtonBundle`, `Slider`, `Toggle`, `Dropdown` | |
| Yazı alanı, ipucu, ilerleme çubuğu | `TextInput`, `Tooltip`, `ProgressBar` | |
| Kaydırılan alan | `Scroll`, `Scrollbar` | |
| Sürükle bırak | `Drag`, `DropTarget` | |
| Klavye ve kolla gezinme | `UiNavigation` | |
| Köşe, kenarlık, gölge, geçişli renk, arkayı bulandırma | `BorderRadius`, `BorderColor`, `BoxShadow`, `BackgroundGradient`, `BackdropBlur` | |
| Arayüz canlandırma, ölçek, güvenli alan | `UiTween`, `UiScale`, `SafeAreaRoot` | |
| Dokunmatik çubuk ve düğme | `VirtualStick`, `VirtualButton` | |
| Can çubuğu | `HealthBar` | |

## Canlandırma

| Özellik | Adı | Not |
|---|---|---|
| İskelet canlandırma | `AnimationPlayer`, `Skeleton` | |
| Durum makinesi, karışım alanı, katman | `AnimationStateMachine`, `BlendSpace`, `AnimationLayers`, `BoneMask` | |
| Kök hareketi | `RootMotion` | |
| Ters kinematik | `IkChains` | |
| Kemiğe eşya takma | `BoneAttachment` | |
| Değer canlandırma | `Tween`, `ColorTween`, `AnimationClip` | |
| Ara sahne | `Shot`, `Cue`, `Staging` | |

## Fizik

| Özellik | Adı | Not |
|---|---|---|
| Katı cisim ve biçimler | `RigidBody`, `Collider`, `PhysicsPlugin`, `Velocity` | |
| Model ölçüsünden çarpışma kutusu | `AutoBoxCollider` | |
| Eklem | `Joint` | Menteşe, yay, kızak, küre, D6 |
| Işın ve biçim sorgusu | `Raycast`, `PhysicsWorld::raycast` | |
| Yürüyen karakter | `CharacterController` | |
| Araba | `VehicleController`, `VehicleTuning` | |
| Tekne, yüzme, batma | `BoatController`, `Afloat`, `Sinking` | |
| Kırılan nesne, patlama | `Breakable`, `Explosion` | |
| Bez bebek | `RagdollBuilder` | |
| Kumaş, ip, yumuşak cisim | `Cloth`, `Rope`, `SoftBodyMesh` | |
| Yerçekimi alanı, su bölgesi | `GravityField`, `FluidZone` | |
| Dövüş: vuruş kutusu, hamle | `FighterController`, `Hitbox`, `Hurtbox`, `CombatMove` | |
| Mermi yolu | `ballistics` | |

## Yapay zekâ

| Özellik | Adı | Not |
|---|---|---|
| Yol bulma | `NavMesh`, `NavGrid`, `NavAgent` | |
| Kalabalığı aynı yere akıtma | `FlowField` | |
| Kaçınma, sürü davranışı | `steering`, `avoidance` | |
| Davranış ağacı, yarar puanı, hedef planlama | `BehaviorTree`, `UtilityBrain`, `GoapPlanner` | |

## Strateji oyunu

| Özellik | Adı | Not |
|---|---|---|
| Seçme, emir, düzen, yerleştirme | `selection`, `order`, `formation`, `placement` | `gizmo-rts` |
| Görüş alanı, ray, yer ağı | `sight`, `rail`, `graph` | |

## Ses

| Özellik | Adı | Not |
|---|---|---|
| Ses çalma, üç boyutlu kaynak, dinleyen | `AudioManager`, `AudioSource`, `AudioListener`, `PlayOptions` | |
| Kanal kanal ses düzeyi | `Mixer` | Müzik, efekt, konuşma |
| Yankı bölgesi | `ReverbZone` | |
| Duvar arkasında boğuk ses | `SoundOcclusion` | |
| Süzgeç, sıkıştırıcı, denkleştirici | `LowPass`, `Compressor`, `Equalizer` | |
| Kalabalıkta ses sınırı | `SoundLimit` | |
| Dosyasız ses | `Wave`, `Noise`, `Blip` | |

## Girdi

| Özellik | Adı | Not |
|---|---|---|
| Klavye, fare, kol, dokunma | `Input`, `Gamepad`, `Touch` | |
| İş adıyla tuş | `ActionMap` | |
| Titreşim | `RumbleRequest` | Android'de yok |
| İmleç biçimi, resmi, gizleme | `CursorOptions`, `CursorShape`, `CursorImages` | |
| Pano | `Clipboard` | |

## Ağ

| Özellik | Adı | Not |
|---|---|---|
| Sunucu ve istemci | `NetworkServer`, `NetworkClient` | |
| Geri sarmalı ağ (dövüş oyunu) | `RollbackSession` | |
| Davet koduyla bağlanma, ara sunucu | `InvitedTransport`, `JoinCode`, `Relay` | Ara sunucuyu oyunun sahibi çalıştırır |
| Kötü bağlantıyı taklit | `NetworkConditions` | |

## Dünya, sahne, kayıt

| Özellik | Adı | Not |
|---|---|---|
| Varlık, bileşen, sistem, olay | `World`, `Commands`, `Schedule`, `Events` | |
| Oyun durumu (menü, oyun) | `State`, `DespawnOnExit` | |
| Sahne dosyası, hazır parça | `SceneData`, `Prefab` | |
| Kayıt dosyası | `SaveData` | |
| Nesne havuzu | `PoolManager`, `Pooled` | |
| Zamanlayıcı, ömür | `Timer`, `DespawnAfter`, `DespawnBelowY` | |
| Envanter, tarif | `Inventory`, `Recipe`, `ItemCatalog` | |
| Oyun sürerken okunan veri dosyası | `HotData` | |
| Oynanışı kaydedip yeniden oynatma | `Recorder`, `Playback` | |
| Betik (Rhai) | `ScriptEngine`, `Script` | |

## Araçlar

| Özellik | Adı | Not |
|---|---|---|
| Editör | `gizmo-studio` | |
| Penceresiz sınama, görüntü alma | `HeadlessFrames`, `GpuFrames` | |
| Komut satırlı ayar | `CVarRegistry`, `DevConsoleState` | Oyunda geliştirici konsolu |
| Hata ayıklama çizgileri | `Gizmos` | |
| Değişen dosyayı yeniden yükleme | `AssetWatcher` | |

## Platformlar

| | Linux, Windows | Android, tarayıcı |
|---|---|---|
| Çizim yolu | Tam | Tek geçişli (forward) |
| Yok | | TAA, SSAO, SSR, SSGI, temas gölgesi, hacimsel ışık, su altının içi, doku sıkıştırma |
| Gölge | Dört basamak | Tek basamak |

macOS denetlenmiyor (CI'da bilerek yok); Linux ARM üzerinde oynanmadı.

## Olmayanlar

Bilerek yapılmayan ya da sırada bekleyenler; aramaya gerek yok.

- **MSAA:** yapılmayacak, karar `CAPABILITY_GAPS.md` A6'da.
- **Hazır kalite düzeyi** (düşük/orta/yüksek tek düğme).
- **Dolu bellekte küçülen dokunun yer açılınca büyümesi** (`set_texture_levels` açıkken var).
- **Telefon için doku sıkıştırma** (ASTC, ETC2).
- **DirectX 12 ve Metal'de** ekran kartı belleğinin ne kadarının dolu olduğu.
- **Kalabalıkta 10.000'den sonrası** 60 karede: işlemci 13-16 ms, RTX 4060 4-5 ms.
