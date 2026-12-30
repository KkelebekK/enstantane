//! English is the key; Turkish is a table. Anything missing falls back to English.
use std::cell::Cell;
use windows::Win32::Globalization::GetUserDefaultUILanguage;

thread_local!(static TR: Cell<bool> = const { Cell::new(false) });

pub fn init() {
    let l = crate::cfg::read(|c| c.lang);
    let sys = unsafe { GetUserDefaultUILanguage() } & 0x3ff == 0x1f;
    TR.set(l == 2 || (l == 0 && sys));
}
pub fn t(s: &'static str) -> &'static str {
    if !TR.get() {
        return s;
    }
    TABLE.iter().find(|x| x.0 == s).map_or(s, |x| x.1)
}

#[rustfmt::skip]
const TABLE: &[(&str, &str)] = &[
    ("Screenshot", "Ekran görüntüsü"), ("Scrolling capture", "Kaydırmalı yakalama"), ("Full screen", "Tam ekran"),
    ("Copy text from screen", "Ekrandan metin kopyala"), ("Scan QR code", "QR kod oku"), ("Pick a colour", "Renk seç"),
    ("Edit latest screenshot", "Son görüntüyü düzenle"), ("Edit clipboard image", "Panodaki resmi düzenle"), ("Recent captures", "Son yakalananlar"),
    ("Copy text", "Metin"), ("Colour", "Renk"), ("Scrolling", "Kaydırmalı"), ("QR code", "QR kod"),
    ("Drag an area · Click a window · Enter: whole screen", "Alan için sürükle · Pencere için tıkla · Enter: tüm ekran"),
    ("Live screen: drag an area · Click a window", "Canlı ekran: alan için sürükle · Pencere için tıkla"),
    ("Drag over the text to copy it", "Kopyalamak için metnin üstünden sürükle"),
    ("Click copies the colour · C copies and stays", "Tıkla: rengi kopyala · C: kopyala ve kal"),
    ("Drag only the part of the page that moves", "Yalnız sayfanın kayan kısmını seç"),
    ("Drag over a QR code", "QR kodun üstünden sürükle"), ("magnifier", "büyüteç"), ("copied", "kopyalandı"),
    ("Lost track: scroll back a little", "İzi kaybettim: biraz geri kaydır"),
    ("Scrolling by itself, stops at the bottom", "Kendisi kaydırıyor, sonda durur"),
    ("Scroll the page slowly, then press Enter", "Sayfayı yavaşça kaydır, bitince Enter"),
    ("Stopped at the size limit", "Boyut sınırında durdu"), ("Choose a larger area", "Daha büyük bir alan seç"),
    ("Cancel", "Vazgeç"), ("Done", "Bitti"), ("Share", "Paylaş"), ("Pin to screen", "Ekrana sabitle"), ("Close", "Kapat"),
    ("Discard", "Sil"), ("QR code found", "QR kod bulundu"), ("Edit", "Düzenle"), ("Copy", "Kopyala"), ("Save", "Kaydet"), ("Show", "Göster"),
    ("Screenshot copied", "Görüntü kopyalandı"), ("The clipboard is busy, try again", "Pano meşgul, yeniden dene"), ("Copied to the clipboard", "Panoya kopyalandı"), ("Open link", "Bağlantıyı aç"),
    ("Text copied", "Metin kopyalandı"), ("No text found", "Metin bulunamadı"), ("No QR code found", "QR kod bulunamadı"),
    ("Saved to", "Kaydedildi:"), ("Take a screenshot first", "Önce bir ekran görüntüsü al"),
    ("There is no image on the clipboard", "Panoda resim yok"), ("The screen could not be captured", "Ekran yakalanamadı"),
    ("Save as…", "Farklı kaydet…"), ("Ignore clicks (undo from the tray)", "Tıklamaları geçir (tepsiden geri alınır)"), ("Close all pins", "Tüm sabitleri kapat"),
    ("Select", "Seç"), ("Arrow", "Ok"), ("Blur", "Bulanıklaştır"), ("Crop", "Kırp"), ("Text", "Metin"), ("Sticker", "Çıkartma"),
    ("Rectangle", "Dikdörtgen"), ("Highlighter", "Fosforlu"), ("Pen", "Kalem"), ("Line", "Çizgi"), ("Ellipse", "Elips"), ("Number", "Numara"),
    ("Solid block", "Dolu blok"), ("Spotlight", "Spot"), ("Expand canvas", "Tuvali genişlet"), ("More tools", "Diğer araçlar"),
    ("Save as…  Ctrl+Shift+S", "Farklı kaydet…  Ctrl+Shift+S"), ("Pin to screen  Ctrl+P", "Ekrana sabitle  Ctrl+P"),
    ("Discard  Ctrl+Del", "Sil  Ctrl+Del"), ("Undo  Ctrl+Z", "Geri al  Ctrl+Z"), ("Redo  Ctrl+Y", "Yinele  Ctrl+Y"),
    ("Background", "Arka plan"), ("Watermark", "Filigran"), ("Drag this into another app", "Başka bir uygulamaya sürükle"), ("Fit", "Tam"),
    ("Thickness", "Kalınlık"), ("Solid", "Dolu"), ("Outline", "Çerçeve"), ("Open", "Açık"), ("Double", "Çift uçlu"), ("Sketchy", "Karalama"),
    ("Pixelate", "Piksel"), ("Soft", "Yumuşak"), ("Erase", "Sil"), ("Blur strength", "Bulanıklık gücü"), ("Text only", "Yalnız metin"),
    ("Smaller", "Küçült"), ("Larger", "Büyüt"), ("Dim", "Karart"), ("White", "Beyaz"), ("Transparent", "Saydam"), ("Shadows", "Gölge"),
    ("Send backward", "Geriye gönder"), ("Bring forward", "Öne getir"), ("Wallpaper", "Duvar kâğıdı"), ("Image…", "Resim…"),
    ("Shift+click a second colour for a gradient", "Geçiş için ikinci renge Shift+tıkla"), ("Ctrl+click removes", "Ctrl+tık siler"),
    ("Save this background", "Bu arka planı sakla"), ("Margin", "Boşluk"), ("Corners", "Köşeler"), ("None", "Yok"), ("Image", "Resim"),
    ("Watermark text", "Filigran metni"), ("Position", "Konum"), ("Size", "Boyut"), ("Opacity", "Opaklık"), ("Rotation", "Açı"),
    ("It has not been copied or saved yet.", "Henüz kopyalanmadı ya da kaydedilmedi."), ("Discard this screenshot?", "Görüntü silinsin mi?"),
    ("Delay", "Gecikme"), ("s", "sn"), ("Open image…", "Resim aç…"), ("Open the screenshots folder", "Görüntü klasörünü aç"),
    ("Make pins clickable again", "Sabitleri yeniden tıklanır yap"), ("Settings…", "Ayarlar…"), ("Settings", "Ayarlar"), ("Quit", "Çık"),
    ("just now", "az önce"), ("min ago", "dk önce"), ("h ago", "sa önce"), ("days ago", "gün önce"),
    ("Your screenshots and recordings appear here", "Görüntülerin ve kayıtların burada durur"), ("Remove", "Kaldır"), ("Clear history", "Geçmişi temizle"),
    ("Remove all recent captures?", "Son yakalananların hepsi silinsin mi?"), ("The file is gone", "Dosya artık yok"), ("Images", "Resimler"),
    ("General", "Genel"), ("Capture", "Yakalama"), ("After capture", "Yakalayınca"), ("Saving", "Kaydetme"), ("Shortcuts", "Kısayollar"),
    ("Text and colour", "Metin ve renk"), ("About", "Hakkında"), ("Start with Windows", "Windows ile başlat"), ("Language", "Dil"), ("System", "Sistem"),
    ("Keep recent captures", "Son yakalananları sakla"), ("The last 12, on this computer only", "Son 12 tanesi, yalnız bu bilgisayarda"),
    ("Hide Enstantane windows from captures", "Enstantane pencerelerini görüntüye alma"), ("Editors and pins stay out of the picture", "Düzenleyici ve sabitler görüntüde çıkmaz"),
    ("Freeze the screen while selecting", "Seçerken ekranı dondur"), ("Menus and videos stand still until you are done", "Menüler ve videolar sen bitirene kadar durur"),
    ("Show the tool bar", "Araç çubuğunu göster"), ("Off", "Kapalı"), ("Include the pointer", "Fare imlecini de al"),
    ("Highlight the window under the pointer", "İmlecin altındaki pencereyi vurgula"), ("Show the last area's outline", "Son alanın çerçevesini göster"),
    ("Press R in the selector to take it again", "Seçicide R aynı alanı yeniden alır"), ("Start with the magnifier on", "Büyüteç açık başlasın"),
    ("Z switches it, the wheel zooms", "Z açıp kapatır, tekerlek yakınlaştırır"), ("Scroll automatically in scrolling captures", "Kaydırmalı yakalamada kendisi kaydırsın"),
    ("Ask each time", "Her seferinde sor"), ("Save and copy", "Kaydet ve kopyala"), ("Open the editor", "Düzenleyiciyi aç"), ("Do this right away", "Hemen şunu yap"),
    ("Always copy to the clipboard too", "Her zaman panoya da kopyala"), ("Copy as image only", "Yalnız resim olarak kopyala"),
    ("Leaves out the file, for apps that paste a file instead of a picture", "Resim yerine dosya yapıştıran uygulamalar için dosyayı koymaz"),
    ("Show the preview", "Önizlemeyi göster"), ("After saving or copying automatically", "Otomatik kaydedince ya da kopyalayınca"),
    ("Keep the preview for", "Önizleme süresi"), ("Until closed", "Kapatana kadar"), ("Automatic", "Otomatik"), ("Top left", "Sol üst"), ("Top right", "Sağ üst"),
    ("Bottom left", "Sol alt"), ("Bottom right", "Sağ alt"), ("Preview position", "Önizleme konumu"), ("Give the preview the keyboard", "Klavye önizlemeye geçsin"),
    ("Enter edits, Ctrl+C copies, Ctrl+S saves, Del discards", "Enter düzenler, Ctrl+C kopyalar, Ctrl+S kaydeder, Del siler"),
    ("Folder", "Klasör"), ("Choose…", "Seç…"), ("Subfolder", "Alt klasör"), ("File name", "Dosya adı"), ("Next number", "Sıradaki numara"), ("Reset", "Sıfırla"),
    ("Format", "Biçim"), ("Save at 100% size", "%100 boyutunda kaydet"),
    ("Shrinks captures from scaled displays to their on-screen size", "Ölçekli ekrandan alınanı ekrandaki boyutuna küçültür"),
    ("Another program is using this shortcut", "Bu kısayolu başka bir program kullanıyor"), ("Press the keys…", "Tuşlara bas…"), ("Clear", "Temizle"),
    ("Screen recording", "Ekran kaydı"), ("Stop recording", "Kaydı durdur"), ("Record", "Kayıt"), ("Recording", "Kayıt"), ("Stop", "Durdur"), ("Play", "Oynat"),
    ("Record: drag an area · Click a window · Enter: whole screen", "Kayıt: alan için sürükle · Pencere için tıkla · Enter: tüm ekran"),
    ("Computer sound", "Bilgisayar sesi"), ("Microphone", "Mikrofon"), ("on", "açık"), ("off", "kapalı"), ("Starting…", "Başlıyor…"), ("Saving…", "Kaydediliyor…"),
    ("Computer sound cannot be recorded right now", "Bilgisayar sesi şu an kaydedilemiyor"),
    ("No microphone. Check Windows Settings › Privacy › Microphone", "Mikrofon yok. Windows Ayarları › Gizlilik › Mikrofon'a bak"),
    ("The recording failed.", "Kayıt başarısız oldu."), ("Stopped: the disk is almost full", "Durdu: disk dolmak üzere"),
    ("Stopped: this drive cannot hold files over 4 GB", "Durdu: bu sürücü 4 GB'tan büyük dosya tutamıyor"), ("Stopped when the computer went to sleep", "Bilgisayar uyuyunca durdu"),
    ("Stopped early by a graphics error. Everything up to there is saved", "Görüntü hatası yüzünden erken durdu. O ana kadarki kısım kayıtlı"), ("Saved, but it could not be renamed:", "Kaydedildi ama adı değiştirilemedi:"),
    ("Recording copied", "Kayıt kopyalandı"),
    ("Open the recordings folder", "Kayıt klasörünü aç"), ("Recordings folder", "Kayıt klasörü"), ("Record computer sound", "Bilgisayar sesini kaydet"),
    ("Record the microphone", "Mikrofonu kaydet"), ("Show the pointer in recordings", "Kayıtta fare imleci görünsün"), ("Frames per second", "Saniyedeki kare"),
    ("60 is smoother, 30 is lighter and makes smaller files", "60 daha akıcı, 30 daha hafif ve dosyası daha küçük"), ("Countdown", "Geri sayım"),
    ("PrtSc opens Enstantane", "PrtSc Enstantane'yi açsın"),
    ("Turns off the Windows Snipping Tool on this key. May need signing out once.", "Bu tuşta Windows'un aracını kapatır. Yeniden oturum açmak gerekebilir."),
    ("Join lines into one paragraph", "Satırları tek paragrafta birleştir"), ("Show the text after copying", "Kopyalayınca metni göster"),
    ("Look for QR codes too", "QR kodlara da bak"), ("In text captures, the preview and the editor", "Metin yakalamada, önizlemede ve düzenleyicide"),
    ("Colour format", "Renk biçimi"), ("Leave out the # sign", "# işaretini koyma"), ("Text recognition languages", "Metin tanıma dilleri"),
    ("Add more under Windows Settings › Time & language › Language", "Yenisi: Windows Ayarları › Zaman ve dil › Dil"),
    ("A small native screenshot and recording tool for Windows. Everything stays on this computer: no account, no telemetry, no network access.\n\nInspired by the screenshot tools of Vorssaint for macOS. Independent project, own code, MIT licence.",
     "Windows için küçük, yerel bir ekran görüntüsü ve kayıt aracı. Her şey bu bilgisayarda kalır: hesap yok, izleme yok, ağ erişimi yok.\n\nmacOS'taki Vorssaint'in ekran görüntüsü araçlarından esinlendi. Bağımsız proje, kendi kodu, MIT lisansı."),
];
