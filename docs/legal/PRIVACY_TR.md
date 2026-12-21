# Polymind Uzaktan Erişim: Kişisel Verilerin Korunması Aydınlatma Metni (TASLAK)

> TASLAK. Bu metin hukuki incelemeden geçmemiştir ve yayımlanmadan önce bir avukat tarafından gözden geçirilmelidir.
> Köşeli parantez içindeki alanları (veri sorumlusu bilgileri) Ahmet doldurmalıdır. Metin, `docs/REMOTE_ACCESS.md`
> belgesindeki tasarıma göre yazılmıştır; tasarım değişirse bu metin de güncellenmelidir.
> Sürüm: taslak-0.1 (2026-12-21)

## 1. Bu metin neyi kapsar

Bu metin yalnızca Polymind'in isteğe bağlı bulut özelliği olan "Uzaktan Erişim" (telefonunuzdan bilgisayarınızdaki
Polymind'i yönetmek) için geçerlidir. Hesap açmadan ve giriş yapmadan Polymind'i kullanırsanız, uygulama
agotasoft.com sunucularına kişisel veri göndermez; her şey bilgisayarınızda kalır.

## 2. Veri sorumlusu

- Unvan / ad soyad: [DOLDURULACAK]
- Adres: [DOLDURULACAK]
- Vergi no / MERSİS no: [DOLDURULACAK]
- VERBİS kaydı: [DOLDURULACAK: gerekli mi, kayıt no]
- İletişim (başvurular için): [DOLDURULACAK: e-posta adresi]

## 3. Hangi veriler işlenir

| Veri | Neden | Saklama süresi |
|------|-------|----------------|
| E-posta adresi (doğrulanmış) | Hesabı tanımak, giriş kodu/bağlantısı göndermek, güvenlik bildirimleri | Hesap silinene kadar |
| GitHub sayısal kimliği (GitHub ile girişte) | Hesabı tanımak. GitHub erişim anahtarı saklanmaz, okunduktan hemen sonra silinir. | Hesap silinene kadar |
| Şartlar kabul kaydı: kabul edilen şartlar sürümü ve kabul zamanı | Şartları kabul ettiğinizi kanıtlamak | Hesap silinene kadar (hesapla birlikte silinir) |
| Cihaz listesi: cihaz adı, türü (bilgisayar/telefon), açık anahtarlar, oluşturulma ve son görülme zamanı | Telefonunuzu bilgisayarınıza yönlendirmek, cihazları yönetmek ve iptal etmek | Hesap silinene kadar; 90 gün hiç kullanılmayan cihaz silinir |
| Bildirim adresleri (Web Push aboneliği, ileride Apple bildirim anahtarı) | "Bir onay bekliyor" bildirimini göndermek | Cihaz iptal edilene, çıkış yapılana veya abonelik sona erene kadar |
| Güvenlik olayları: giriş, cihaz ekleme/iptal, şartların kabulü (zaman, olay türü, cihaz) | Hesabınızın güvenliği; size gösterilir | 90 gün |
| IP adresi | Kötüye kullanımı ve aşırı yüklenmeyi sınırlamak (hız sınırı) | En fazla 7 gün (veya /24 ağına kısaltılmış olarak) |
| Bağlantı sayaçları (zaman, olay türü, bayt sayısı, hash'lenmiş hesap kimliği) | Hizmeti işletmek, kötüye kullanımı sınırlamak | Kimliksiz toplu istatistik olarak; kişiye bağlı kayıt 7 günü geçmez |

## 4. Hangi veriler işlenmez

- Sohbet içerikleri, dosyalar, onay metinleri ve komutlar. Bunlar telefonunuz ile bilgisayarınız arasında uçtan uca
  şifrelenir; anahtarlar yalnızca cihazlarınızdadır. Sunucumuz bu verileri okuyamaz ve saklamaz.
- Sağlayıcı API anahtarları (model sağlayıcılarına ait anahtarlar), MCP sırları, ağ geçidi anahtarları. Bunlar
  bilgisayarınızdan hiç çıkmaz.
- Parolalar. Parola kullanılmaz.
- Reklam, izleme veya profilleme verisi. Pazarlama e-postası gönderilmez.

Sunucumuzun görebildiği şey yönlendirme bilgisidir: hangi hesabın hangi cihazının ne zaman bağlandığı ve ne kadar
veri aktığı.

## 5. İşleme amaçları ve hukuki sebepler

- Hizmeti sunmak (hesap, cihaz eşleştirme, bağlantı): sözleşmenin kurulması veya ifası (KVKK m. 5/2-c).
- Güvenlik, kötüye kullanımın önlenmesi, hız sınırları: meşru menfaat (KVKK m. 5/2-f) ve veri güvenliği yükümlülüğü (m. 12).
- Şartların kabul kaydı ve yasal yükümlülükler: hukuki yükümlülük / hakkın tesisi (m. 5/2-ç, m. 5/2-e).
- [HUKUKİ İNCELEME GEREKLİ: açık rıza gerektiren bir işleme olup olmadığı.]

## 6. Verilerin aktarıldığı taraflar (veri işleyenler ve alıcılar)

Aşağıdaki liste taslaktır ve kesinleştirilmelidir.

| Taraf | Rol | Gördüğü veri |
|-------|-----|--------------|
| [DOLDURULACAK: sunucu barındırma sağlayıcısı, ülke] | Sunucu | Tüm hesap verileri (şifrelenmiş içerik yoktur) |
| Cloudflare | Trafik tüneli ve saldırı koruması | IP adresi, bağlantı meta verisi; uçtan uca şifreli içeriği okuyamaz |
| [DOLDURULACAK: e-posta barındırma sağlayıcısı] | Giriş kodu e-postasının gönderimi | E-posta adresi, e-posta içeriği (giriş kodu) |
| GitHub | Giriş (isteğe bağlı) | GitHub kimliği ve doğrulanmış e-posta adresi |
| Apple, Google, Mozilla, Microsoft (tarayıcı ve cihaz bildirim servisleri) | Bildirim iletimi | Bildirimin gönderildiği gerçeği ve sabit metin; onay veya sohbet içeriği yok |

Bu taraflardan bazıları yurt dışında olabilir. Yurt dışına aktarım KVKK m. 9 kapsamındadır;
[HUKUKİ İNCELEME GEREKLİ: aktarım dayanağı (yeterlilik kararı, standart sözleşme, taahhüt vb.) ve gerekli bildirimler].

## 7. Haklarınız (KVKK m. 11)

Veri sorumlusuna başvurarak şunları talep edebilirsiniz: verilerinizin işlenip işlenmediğini öğrenmek; işlenmişse bilgi
istemek; amacına uygun kullanılıp kullanılmadığını öğrenmek; aktarıldığı kişileri bilmek; eksik veya yanlış işlenmişse
düzeltilmesini istemek; silinmesini veya yok edilmesini istemek; bu işlemlerin aktarıldığı üçüncü kişilere bildirilmesini
istemek; otomatik sistemle aleyhinize bir sonuç çıkmasına itiraz etmek; kanuna aykırı işleme nedeniyle zarar görürseniz
zararın giderilmesini istemek.

Uygulama içinden de yapabilirsiniz:
- **Silme:** Ayarlar > Erişim > Uzaktan erişim > "Hesabımı sil". Hesap, cihazlar, bildirim adresleri ve güvenlik olayları hemen silinir.
- **Dışa aktarma:** aynı yerde "Verilerimi indir" ile hesap verileriniz JSON olarak indirilir.
- **Cihaz iptali:** kayıp telefonu bilgisayardan veya hesap sayfasından iptal edebilirsiniz.

Başvurularınıza en geç 30 gün içinde yanıt veririz. Cevaptan memnun kalmazsanız Kişisel Verileri Koruma Kurulu'na
şikayet hakkınız saklıdır.

## 8. Güvenlik

Sohbet içeriği uçtan uca şifrelidir (Noise protokol ailesi). Cihaz anahtarları cihazlarda, işletim sisteminin anahtar
deposunda tutulur. Oturum anahtarları sunucuda yalnızca özet (hash) olarak saklanır. Kayıtlarda içerik, anahtar veya
kod yer almaz. Bir veri ihlali olursa, ilgili mevzuata uygun olarak Kurul'a ve etkilenen kişilere en kısa sürede ve
mevzuattaki süre içinde (şu an 72 saat) bildirim yapılır.

## 9. Çocuklar

Hizmet yetişkinlere yöneliktir; 18 yaşından küçüklere yönelik özellik sunulmaz.

## 10. Değişiklikler

Bu metin değişirse yeni sürüm uygulamada gösterilir; önemli değişikliklerde yeniden onay istenebilir.

## Taslak notları (yayımlanmadan önce silinecek)

- Bölüm 2 ve 6'daki köşeli parantezli alanlar doldurulmalı.
- Barındırma sağlayıcısının ülkesi ve disk şifreleme politikası öğrenilmeli (bkz. REMOTE_ACCESS.md, "Infra facts").
- Saklama sürelerinin (7 gün IP, 90 gün güvenlik olayı) röle uygulamasında gerçekten uygulandığı test edilmeli.
- Hukuki inceleme: veri sorumlusu bilgileri, VERBİS yükümlülüğü, yurt dışı aktarım, hukuki sebepler.
