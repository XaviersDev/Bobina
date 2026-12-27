"""Builds the pages in docs/ from the texts below: python site/build.py [address]

The names of buttons and shortcuts come from src/text.rs and src/settings.rs, so the site says what the program says.
"""
import html, json, os, pathlib, re, sys

ROOT = pathlib.Path(__file__).parent.parent
OUT = ROOT / "docs"
BASE = (sys.argv[1] if len(sys.argv) > 1 else "https://xaviersdev.github.io/Bobina").rstrip("/")
REPO = "https://github.com/XaviersDev/Bobina"
CHAT = "https://fluxer.gg/tsNKkV1B"
FILE = REPO + "/releases/latest/download/bobina-setup.exe"
VERSION = re.search(r'^version = "(.+?)"', (ROOT / "Cargo.toml").read_text(), re.M)[1]

source = (ROOT / "src/text.rs").read_text(encoding="utf-8")
LANGS = re.findall(r'^    \("(\w\w)", "(.+?)"\),', source, re.M)
APP = {k: re.findall(r'"(.*?)"', v) for k, v in re.findall(r"^    (\w+): (\".+\");$", source, re.M)}
KEYS = dict(re.findall(r'(\w+): "(.+?)"\.into\(\)', (ROOT / "src/settings.rs").read_text()))

TEXTS = {
    "ru": dict(
        title="Bobina - запись экрана и мгновенный повтор для Windows",
        about="Бесплатная запись экрана и игр для Windows. Мгновенный повтор, оверлей, FPS и температура. Написана на Rust, один файл на 3 МБ.",
        load="Скачать", code="Исходный код", scene="Оверлей Bobina поверх игры: запись, повтор, снимок, микрофон, FPS и температура", window="Окно Bobina во время записи",
        rows=[("Видео", "H.264, HEVC, AV1, до 4K и 240 кадров"), ("Повтор", "от 30 секунд до 30 минут"), ("Редактор", "обрезка, склейка, текст, стикеры, 9:16"), ("Звук", "компьютер и микрофон, вместе или отдельно"),
              ("Видеопамять", "от 37 МБ при 1080p 60"), ("Процессор", "меньше 1 %"), ("Видеокарта", "NVIDIA, AMD, Intel (бета)"),
              ("Поверх игры", "FPS, температура, загрузка, память"), ("Файлы", "MP4 и MKV, у каждой игры своя папка"), ("Система", "Windows 10 2004 и новее"), ("Цена", "бесплатно, код открыт")],
        faq=[("Сколько места занимает запись?", "Битрейт задаёт потолок: при 40 Мбит это до 300 МБ в минуту. Спокойная картинка весит намного меньше."),
             ("Что будет с записью, если компьютер выключится?", "Файл сохранится до последних секунд и откроется как обычно."),
             ("Работает ли вместе с оверлеем NVIDIA?", "Клавиши по умолчанию те же. Bobina покажет, что они заняты, и предложит отключить оверлей. Клавиши можно поменять."),
             ("Что уходит в интернет?", "Только проверка новой версии на GitHub, её можно выключить. Записи остаются на компьютере."),
             ("Почему Windows предупреждает о файле?", "У программы пока нет цифровой подписи. Код открыт, сумма SHA-256 указана на странице выпуска.")]),
    "uk": dict(
        title="Bobina - запис екрана та миттєвий повтор для Windows",
        about="Безкоштовний запис екрана та ігор для Windows. Миттєвий повтор, оверлей, FPS і температура. Написана на Rust, один файл на 3 МБ.",
        load="Завантажити", code="Вихідний код", scene="Оверлей Bobina поверх гри: запис, повтор, знімок, мікрофон, FPS і температура", window="Вікно Bobina під час запису",
        rows=[("Відео", "H.264, HEVC, AV1, до 4K і 240 кадрів"), ("Повтор", "від 30 секунд до 30 хвилин"), ("Редактор", "обрізка, склейка, текст, стікери, 9:16"), ("Звук", "комп'ютер і мікрофон, разом або окремо"),
              ("Відеопам'ять", "від 37 МБ при 1080p 60"), ("Процесор", "менше 1 %"), ("Відеокарта", "NVIDIA, AMD, Intel (бета)"),
              ("Поверх гри", "FPS, температура, навантаження, пам'ять"), ("Файли", "MP4 і MKV, для кожної гри своя папка"), ("Система", "Windows 10 2004 і новіші"), ("Ціна", "безкоштовно, код відкритий")],
        faq=[("Скільки місця займає запис?", "Бітрейт задає межу: при 40 Мбіт це до 300 МБ за хвилину. Спокійна картинка важить набагато менше."),
             ("Що буде із записом, якщо комп'ютер вимкнеться?", "Файл збережеться до останніх секунд і відкриється як завжди."),
             ("Чи працює разом з оверлеєм NVIDIA?", "Клавіші типово ті самі. Bobina покаже, що вони зайняті, і запропонує вимкнути оверлей. Клавіші можна змінити."),
             ("Що надсилається в інтернет?", "Лише перевірка нової версії на GitHub, її можна вимкнути. Записи лишаються на комп'ютері."),
             ("Чому Windows попереджає про файл?", "Програма поки не має цифрового підпису. Код відкритий, сума SHA-256 вказана на сторінці випуску.")]),
    "en": dict(
        title="Bobina - screen recorder with instant replay for Windows",
        about="Free screen and game recorder for Windows. Instant replay, overlay, FPS and temperature. Written in Rust, a single 3 MB file.",
        load="Download", code="Source code", scene="Bobina overlay on top of a game: recording, replay, screenshot, microphone, FPS and temperature", window="Bobina window while recording",
        rows=[("Video", "H.264, HEVC, AV1, up to 4K and 240 fps"), ("Replay", "from 30 seconds to 30 minutes"), ("Editor", "trim, join, text, stickers, 9:16"), ("Audio", "computer and microphone, together or separate"),
              ("Video memory", "from 37 MB at 1080p 60"), ("Processor", "less than 1%"), ("Graphics card", "NVIDIA, AMD, Intel (beta)"),
              ("Over the game", "FPS, temperature, load, memory"), ("Files", "MP4 and MKV, a folder for every game"), ("System", "Windows 10 2004 and newer"), ("Price", "free and open source")],
        faq=[("How much space does a recording take?", "The bitrate is a ceiling: at 40 Mbps it is up to 300 MB per minute. A calm picture takes far less."),
             ("What happens to a recording if the computer shuts down?", "The file is kept up to the last few seconds and opens as usual."),
             ("Does it work alongside the NVIDIA overlay?", "The default shortcuts are the same. Bobina shows that they are taken and offers to turn the overlay off. You can also change the shortcuts."),
             ("What is sent to the internet?", "Only a check for a new version on GitHub, and it can be turned off. Recordings stay on the computer."),
             ("Why does Windows warn about the file?", "The program has no digital signature yet. The code is open, and the SHA-256 sum is on the release page.")]),
    "de": dict(
        title="Bobina - Bildschirmaufnahme mit Sofort-Replay für Windows",
        about="Kostenlose Bildschirm- und Spielaufnahme für Windows. Sofort-Replay, Overlay, FPS und Temperatur. In Rust geschrieben, eine Datei mit 3 MB.",
        load="Herunterladen", code="Quellcode", scene="Bobina-Overlay über einem Spiel: Aufnahme, Replay, Screenshot, Mikrofon, FPS und Temperatur", window="Bobina-Fenster während der Aufnahme",
        rows=[("Video", "H.264, HEVC, AV1, bis 4K und 240 fps"), ("Replay", "von 30 Sekunden bis 30 Minuten"), ("Editor", "schneiden, verbinden, Text, Sticker, 9:16"), ("Ton", "Computer und Mikrofon, zusammen oder getrennt"),
              ("Videospeicher", "ab 37 MB bei 1080p 60"), ("Prozessor", "unter 1 %"), ("Grafikkarte", "NVIDIA, AMD, Intel (Beta)"),
              ("Über dem Spiel", "FPS, Temperatur, Auslastung, Speicher"), ("Dateien", "MP4 und MKV, ein Ordner je Spiel"), ("System", "Windows 10 2004 und neuer"), ("Preis", "kostenlos und quelloffen")],
        faq=[("Wie viel Platz braucht eine Aufnahme?", "Die Bitrate ist eine Obergrenze: Bei 40 Mbit sind es bis zu 300 MB pro Minute. Ein ruhiges Bild braucht viel weniger."),
             ("Was passiert mit der Aufnahme, wenn der Computer ausgeht?", "Die Datei bleibt bis auf die letzten Sekunden erhalten und lässt sich normal öffnen."),
             ("Läuft es neben dem NVIDIA-Overlay?", "Die Tasten sind standardmäßig dieselben. Bobina zeigt an, dass sie belegt sind, und bietet an, das Overlay auszuschalten. Die Tasten lassen sich ändern."),
             ("Was wird ins Internet gesendet?", "Nur die Suche nach einer neuen Version auf GitHub, und die lässt sich abschalten. Aufnahmen bleiben auf dem Computer."),
             ("Warum warnt Windows vor der Datei?", "Das Programm hat noch keine digitale Signatur. Der Code ist offen, die SHA-256-Summe steht auf der Release-Seite.")]),
    "es": dict(
        title="Bobina - grabador de pantalla con repetición para Windows",
        about="Grabador gratuito de pantalla y juegos para Windows. Repetición instantánea, overlay, FPS y temperatura. Escrito en Rust, un archivo de 3 MB.",
        load="Descargar", code="Código fuente", scene="Overlay de Bobina sobre un juego: grabación, repetición, captura, micrófono, FPS y temperatura", window="Ventana de Bobina durante la grabación",
        rows=[("Vídeo", "H.264, HEVC, AV1, hasta 4K y 240 fps"), ("Repetición", "de 30 segundos a 30 minutos"), ("Editor", "recortar, unir, texto, stickers, 9:16"), ("Audio", "equipo y micrófono, juntos o separados"),
              ("Memoria de vídeo", "desde 37 MB a 1080p 60"), ("Procesador", "menos del 1 %"), ("Tarjeta gráfica", "NVIDIA, AMD, Intel (beta)"),
              ("Sobre el juego", "FPS, temperatura, carga, memoria"), ("Archivos", "MP4 y MKV, una carpeta por juego"), ("Sistema", "Windows 10 2004 o posterior"), ("Precio", "gratis y de código abierto")],
        faq=[("¿Cuánto espacio ocupa una grabación?", "El bitrate es un límite: a 40 Mbps son hasta 300 MB por minuto. Una imagen tranquila ocupa mucho menos."),
             ("¿Qué pasa con la grabación si el equipo se apaga?", "El archivo se conserva salvo los últimos segundos y se abre con normalidad."),
             ("¿Funciona junto al overlay de NVIDIA?", "Las teclas predeterminadas son las mismas. Bobina avisa de que están ocupadas y ofrece desactivar el overlay. Las teclas se pueden cambiar."),
             ("¿Qué se envía a internet?", "Solo la comprobación de una versión nueva en GitHub, y se puede desactivar. Las grabaciones se quedan en el equipo."),
             ("¿Por qué Windows avisa sobre el archivo?", "El programa aún no tiene firma digital. El código es abierto y la suma SHA-256 está en la página de la versión.")]),
    "pt": dict(
        title="Bobina - gravador de tela com replay instantâneo para Windows",
        about="Gravador gratuito de tela e jogos para Windows. Replay instantâneo, overlay, FPS e temperatura. Escrito em Rust, um arquivo de 3 MB.",
        load="Baixar", code="Código-fonte", scene="Overlay do Bobina sobre um jogo: gravação, replay, captura, microfone, FPS e temperatura", window="Janela do Bobina durante a gravação",
        rows=[("Vídeo", "H.264, HEVC, AV1, até 4K e 240 fps"), ("Replay", "de 30 segundos a 30 minutos"), ("Editor", "cortar, juntar, texto, stickers, 9:16"), ("Áudio", "computador e microfone, juntos ou separados"),
              ("Memória de vídeo", "a partir de 37 MB em 1080p 60"), ("Processador", "menos de 1%"), ("Placa de vídeo", "NVIDIA, AMD, Intel (beta)"),
              ("Sobre o jogo", "FPS, temperatura, uso, memória"), ("Arquivos", "MP4 e MKV, uma pasta por jogo"), ("Sistema", "Windows 10 2004 ou mais recente"), ("Preço", "grátis e de código aberto")],
        faq=[("Quanto espaço ocupa uma gravação?", "O bitrate é um limite: a 40 Mbps são até 300 MB por minuto. Uma imagem calma ocupa bem menos."),
             ("O que acontece com a gravação se o computador desligar?", "O arquivo é preservado, menos os últimos segundos, e abre normalmente."),
             ("Funciona junto com o overlay da NVIDIA?", "As teclas padrão são as mesmas. O Bobina mostra que estão em uso e oferece desligar o overlay. As teclas podem ser alteradas."),
             ("O que é enviado para a internet?", "Só a verificação de nova versão no GitHub, e ela pode ser desligada. As gravações ficam no computador."),
             ("Por que o Windows avisa sobre o arquivo?", "O programa ainda não tem assinatura digital. O código é aberto e a soma SHA-256 está na página da versão.")]),
    "fr": dict(
        title="Bobina - enregistreur d'écran avec replay pour Windows",
        about="Enregistreur d'écran et de jeux gratuit pour Windows. Replay instantané, overlay, FPS et température. Écrit en Rust, un seul fichier de 3 Mo.",
        load="Télécharger", code="Code source", scene="Overlay de Bobina par-dessus un jeu : enregistrement, replay, capture, micro, FPS et température", window="Fenêtre de Bobina pendant l'enregistrement",
        rows=[("Vidéo", "H.264, HEVC, AV1, jusqu'à 4K et 240 fps"), ("Replay", "de 30 secondes à 30 minutes"), ("Éditeur", "couper, assembler, texte, stickers, 9:16"), ("Son", "ordinateur et micro, ensemble ou séparés"),
              ("Mémoire vidéo", "à partir de 37 Mo en 1080p 60"), ("Processeur", "moins de 1 %"), ("Carte graphique", "NVIDIA, AMD, Intel (bêta)"),
              ("Par-dessus le jeu", "FPS, température, charge, mémoire"), ("Fichiers", "MP4 et MKV, un dossier par jeu"), ("Système", "Windows 10 2004 et plus récent"), ("Prix", "gratuit et open source")],
        faq=[("Quelle place prend un enregistrement ?", "Le débit est un plafond : à 40 Mbit, c'est au plus 300 Mo par minute. Une image calme prend beaucoup moins."),
             ("Que devient l'enregistrement si l'ordinateur s'éteint ?", "Le fichier est conservé, sauf les dernières secondes, et s'ouvre normalement."),
             ("Fonctionne-t-il à côté de l'overlay NVIDIA ?", "Les touches par défaut sont les mêmes. Bobina indique qu'elles sont prises et propose de désactiver l'overlay. Les touches peuvent être changées."),
             ("Qu'est-ce qui est envoyé sur internet ?", "Seulement la recherche d'une nouvelle version sur GitHub, et elle peut être désactivée. Les enregistrements restent sur l'ordinateur."),
             ("Pourquoi Windows met-il en garde contre le fichier ?", "Le programme n'a pas encore de signature numérique. Le code est ouvert et la somme SHA-256 figure sur la page de la version.")]),
    "it": dict(
        title="Bobina - registratore schermo con replay per Windows",
        about="Registratore gratuito di schermo e giochi per Windows. Replay istantaneo, overlay, FPS e temperatura. Scritto in Rust, un file da 3 MB.",
        load="Scarica", code="Codice sorgente", scene="Overlay di Bobina sopra un gioco: registrazione, replay, screenshot, microfono, FPS e temperatura", window="Finestra di Bobina durante la registrazione",
        rows=[("Video", "H.264, HEVC, AV1, fino a 4K e 240 fps"), ("Replay", "da 30 secondi a 30 minuti"), ("Editor", "taglio, unione, testo, sticker, 9:16"), ("Audio", "computer e microfono, insieme o separati"),
              ("Memoria video", "da 37 MB a 1080p 60"), ("Processore", "meno dell'1%"), ("Scheda video", "NVIDIA, AMD, Intel (beta)"),
              ("Sopra il gioco", "FPS, temperatura, carico, memoria"), ("File", "MP4 e MKV, una cartella per gioco"), ("Sistema", "Windows 10 2004 e successivi"), ("Prezzo", "gratis e open source")],
        faq=[("Quanto spazio occupa una registrazione?", "Il bitrate è un tetto: a 40 Mbps sono al massimo 300 MB al minuto. Un'immagine calma occupa molto meno."),
             ("Che succede alla registrazione se il computer si spegne?", "Il file resta, tranne gli ultimi secondi, e si apre normalmente."),
             ("Funziona insieme all'overlay NVIDIA?", "I tasti predefiniti sono gli stessi. Bobina segnala che sono occupati e propone di disattivare l'overlay. I tasti si possono cambiare."),
             ("Che cosa viene inviato su internet?", "Solo il controllo di una nuova versione su GitHub, e si può disattivare. Le registrazioni restano sul computer."),
             ("Perché Windows avvisa sul file?", "Il programma non ha ancora una firma digitale. Il codice è aperto e la somma SHA-256 è nella pagina della versione.")]),
    "pl": dict(
        title="Bobina - nagrywanie ekranu i powtórki dla Windows",
        about="Darmowe nagrywanie ekranu i gier dla Windows. Natychmiastowa powtórka, nakładka, FPS i temperatura. Napisane w Rust, jeden plik 3 MB.",
        load="Pobierz", code="Kod źródłowy", scene="Nakładka Bobina na grze: nagrywanie, powtórka, zrzut ekranu, mikrofon, FPS i temperatura", window="Okno Bobina podczas nagrywania",
        rows=[("Wideo", "H.264, HEVC, AV1, do 4K i 240 fps"), ("Powtórka", "od 30 sekund do 30 minut"), ("Edytor", "przycinanie, łączenie, tekst, naklejki, 9:16"), ("Dźwięk", "komputer i mikrofon, razem lub osobno"),
              ("Pamięć wideo", "od 37 MB przy 1080p 60"), ("Procesor", "poniżej 1%"), ("Karta graficzna", "NVIDIA, AMD, Intel (beta)"),
              ("Na ekranie gry", "FPS, temperatura, obciążenie, pamięć"), ("Pliki", "MP4 i MKV, folder dla każdej gry"), ("System", "Windows 10 2004 i nowsze"), ("Cena", "za darmo, otwarty kod")],
        faq=[("Ile miejsca zajmuje nagranie?", "Bitrate to górny limit: przy 40 Mb/s jest to do 300 MB na minutę. Spokojny obraz zajmuje dużo mniej."),
             ("Co się stanie z nagraniem, gdy komputer się wyłączy?", "Plik zostanie zachowany poza ostatnimi sekundami i otworzy się normalnie."),
             ("Czy działa razem z nakładką NVIDIA?", "Domyślne klawisze są takie same. Bobina pokaże, że są zajęte, i zaproponuje wyłączenie nakładki. Klawisze można zmienić."),
             ("Co jest wysyłane do internetu?", "Tylko sprawdzenie nowej wersji na GitHubie, które można wyłączyć. Nagrania zostają na komputerze."),
             ("Dlaczego Windows ostrzega przed plikiem?", "Program nie ma jeszcze podpisu cyfrowego. Kod jest otwarty, a suma SHA-256 znajduje się na stronie wydania.")]),
    "sv": dict(
        title="Bobina - skärminspelning med repris för Windows",
        about="Gratis inspelning av skärm och spel för Windows. Direkt repris, overlay, FPS och temperatur. Skriven i Rust, en fil på 3 MB.",
        load="Ladda ner", code="Källkod", scene="Bobinas overlay ovanpå ett spel: inspelning, repris, skärmbild, mikrofon, FPS och temperatur", window="Bobinas fönster under inspelning",
        rows=[("Video", "H.264, HEVC, AV1, upp till 4K och 240 fps"), ("Repris", "från 30 sekunder till 30 minuter"), ("Redigering", "klippa, foga ihop, text, klistermärken, 9:16"), ("Ljud", "dator och mikrofon, tillsammans eller separat"),
              ("Videominne", "från 37 MB i 1080p 60"), ("Processor", "under 1 %"), ("Grafikkort", "NVIDIA, AMD, Intel (beta)"),
              ("Ovanpå spelet", "FPS, temperatur, belastning, minne"), ("Filer", "MP4 och MKV, en mapp per spel"), ("System", "Windows 10 2004 och senare"), ("Pris", "gratis med öppen källkod")],
        faq=[("Hur mycket plats tar en inspelning?", "Bithastigheten är ett tak: vid 40 Mbit blir det högst 300 MB per minut. En lugn bild tar mycket mindre."),
             ("Vad händer med inspelningen om datorn stängs av?", "Filen finns kvar, utom de sista sekunderna, och öppnas som vanligt."),
             ("Fungerar det tillsammans med NVIDIAs overlay?", "Tangenterna är desamma från början. Bobina visar att de är upptagna och erbjuder att stänga av overlayen. Tangenterna går att ändra."),
             ("Vad skickas till internet?", "Bara en sökning efter ny version på GitHub, och den går att stänga av. Inspelningarna stannar på datorn."),
             ("Varför varnar Windows för filen?", "Programmet har ingen digital signatur ännu. Koden är öppen och SHA-256-summan finns på versionens sida.")]),
    "tr": dict(
        title="Bobina - Windows için ekran kaydı ve anında tekrar",
        about="Windows için ücretsiz ekran ve oyun kaydı. Anında tekrar, overlay, FPS ve sıcaklık. Rust ile yazıldı, 3 MB tek dosya.",
        load="İndir", code="Kaynak kodu", scene="Oyunun üzerinde Bobina: kayıt, tekrar, ekran görüntüsü, mikrofon, FPS ve sıcaklık", window="Kayıt sırasında Bobina penceresi",
        rows=[("Video", "H.264, HEVC, AV1, 4K ve 240 fps'ye kadar"), ("Tekrar", "30 saniyeden 30 dakikaya kadar"), ("Düzenleyici", "kesme, birleştirme, metin, çıkartma, 9:16"), ("Ses", "bilgisayar ve mikrofon, birlikte veya ayrı"),
              ("Ekran kartı belleği", "1080p 60'ta 37 MB'tan başlar"), ("İşlemci", "%1'den az"), ("Ekran kartı", "NVIDIA, AMD, Intel (beta)"),
              ("Oyunun üzerinde", "FPS, sıcaklık, yük, bellek"), ("Dosyalar", "MP4 ve MKV, her oyuna ayrı klasör"), ("Sistem", "Windows 10 2004 ve üzeri"), ("Fiyat", "ücretsiz ve açık kaynak")],
        faq=[("Bir kayıt ne kadar yer kaplar?", "Bit hızı bir üst sınırdır: 40 Mbps'de dakikada en fazla 300 MB. Sakin bir görüntü çok daha az yer kaplar."),
             ("Bilgisayar kapanırsa kayda ne olur?", "Dosya son birkaç saniye dışında korunur ve normal şekilde açılır."),
             ("NVIDIA overlay ile birlikte çalışır mı?", "Varsayılan tuşlar aynıdır. Bobina tuşların kullanımda olduğunu gösterir ve overlay'i kapatmayı önerir. Tuşlar değiştirilebilir."),
             ("İnternete ne gönderilir?", "Yalnızca GitHub'da yeni sürüm denetimi, o da kapatılabilir. Kayıtlar bilgisayarda kalır."),
             ("Windows neden dosya için uyarı veriyor?", "Programın henüz dijital imzası yok. Kod açık, SHA-256 toplamı sürüm sayfasında.")]),
}

# What the comparison says. NVIDIA App: only GeForce in its requirements. OBS: 21600 s is the limit in its settings.
# Xbox Game Bar: recording of the desktop is not offered, the longest clip is 10 minutes.
# The share: 37 MB for 1080p 60 in H.264 as the task manager counts, on a screen of 120 Hz or more; 54 MB on a slower one
# or with a game in exclusive full screen. That is 0.45 % and 0.66 % of 8 GB. The picture is a card of 32 GB: two cells of 1768.
MORE = {
    "ru": dict(head="Запись экрана, которая берёт менее 1 % видеопамяти", lead="Мгновенный повтор, оверлей и FPS в игре. Проверено в GTA VI на карте с 8 ГБ. Написана на Rust, бесплатно.",
               rest="остальное игре", yes="да", no="нет", hours="6 ч", rows=["Работает на AMD", "Длина повтора, до", "Оверлей в игре", "Запись рабочего стола", "Открытый код"],
               rust="Написана на Rust", why="Внутри нет ни Electron, ни браузера. Интерфейс рисуется без видеокарты, она достаётся игре."),
    "uk": dict(head="Запис екрана, який бере менше 1 % відеопам'яті", lead="Миттєвий повтор, оверлей і FPS у грі. Перевірено в GTA VI на карті з 8 ГБ. Написано на Rust, безкоштовно.",
               rest="решта для гри", yes="так", no="ні", hours="6 год", rows=["Працює на AMD", "Довжина повтору, до", "Оверлей у грі", "Запис робочого стола", "Відкритий код"],
               rust="Написана на Rust", why="Усередині немає ні Electron, ні браузера. Інтерфейс малюється без відеокарти, вона дістається грі."),
    "en": dict(head="Screen recording that takes less than 1% of video memory", lead="Instant replay, overlay and FPS in the game. Tested in GTA VI on an 8 GB card. Written in Rust, free.",
               rest="the rest is for the game", yes="yes", no="no", hours="6 h", rows=["Works on AMD", "Replay, up to", "In-game overlay", "Desktop recording", "Open source"],
               rust="Written in Rust", why="No Electron and no browser inside. The interface is drawn without the graphics card, which is left to the game."),
    "de": dict(head="Bildschirmaufnahme mit weniger als 1 % des Videospeichers", lead="Sofort-Replay, Overlay und FPS im Spiel. Getestet in GTA VI auf einer Karte mit 8 GB. In Rust geschrieben, kostenlos.",
               rest="der Rest gehört dem Spiel", yes="ja", no="nein", hours="6 Std.", rows=["Läuft mit AMD", "Replay, bis zu", "Overlay im Spiel", "Desktop-Aufnahme", "Quelloffen"],
               rust="In Rust geschrieben", why="Kein Electron und kein Browser im Inneren. Die Oberfläche wird ohne Grafikkarte gezeichnet, die gehört dem Spiel."),
    "es": dict(head="Graba la pantalla con menos del 1 % de la memoria de vídeo", lead="Repetición instantánea, overlay y FPS en el juego. Probado en GTA VI con una tarjeta de 8 GB. Escrito en Rust, gratis.",
               rest="el resto es para el juego", yes="sí", no="no", hours="6 h", rows=["Funciona con AMD", "Repetición, hasta", "Overlay en el juego", "Graba el escritorio", "Código abierto"],
               rust="Escrito en Rust", why="Dentro no hay Electron ni navegador. La interfaz se dibuja sin la tarjeta gráfica, que queda para el juego."),
    "pt": dict(head="Grava a tela com menos de 1% da memória de vídeo", lead="Replay instantâneo, overlay e FPS no jogo. Testado no GTA VI em uma placa de 8 GB. Escrito em Rust, grátis.",
               rest="o resto é do jogo", yes="sim", no="não", hours="6 h", rows=["Funciona com AMD", "Replay, até", "Overlay no jogo", "Grava a área de trabalho", "Código aberto"],
               rust="Escrito em Rust", why="Sem Electron nem navegador por dentro. A interface é desenhada sem a placa de vídeo, que fica para o jogo."),
    "fr": dict(head="Enregistrer l'écran avec moins de 1 % de la mémoire vidéo", lead="Replay instantané, overlay et FPS en jeu. Testé dans GTA VI sur une carte de 8 Go. Écrit en Rust, gratuit.",
               rest="le reste est pour le jeu", yes="oui", no="non", hours="6 h", rows=["Fonctionne sur AMD", "Replay, jusqu'à", "Overlay en jeu", "Capture du bureau", "Open source"],
               rust="Écrit en Rust", why="Ni Electron ni navigateur à l'intérieur. L'interface est dessinée sans la carte graphique, qui reste au jeu."),
    "it": dict(head="Registra lo schermo con meno dell'1% della memoria video", lead="Replay istantaneo, overlay e FPS nel gioco. Provato in GTA VI su una scheda da 8 GB. Scritto in Rust, gratis.",
               rest="il resto è per il gioco", yes="sì", no="no", hours="6 ore", rows=["Funziona su AMD", "Replay, fino a", "Overlay nel gioco", "Registra il desktop", "Open source"],
               rust="Scritto in Rust", why="Dentro non c'è né Electron né un browser. L'interfaccia è disegnata senza la scheda video, che resta al gioco."),
    "pl": dict(head="Nagrywanie ekranu za mniej niż 1% pamięci wideo", lead="Natychmiastowa powtórka, nakładka i FPS w grze. Sprawdzone w GTA VI na karcie 8 GB. Napisane w Rust, za darmo.",
               rest="reszta dla gry", yes="tak", no="nie", hours="6 godz.", rows=["Działa na AMD", "Powtórka, do", "Nakładka w grze", "Nagrywanie pulpitu", "Otwarty kod"],
               rust="Napisany w Rust", why="W środku nie ma Electrona ani przeglądarki. Interfejs jest rysowany bez karty graficznej, która zostaje dla gry."),
    "sv": dict(head="Skärminspelning som tar mindre än 1 % av videominnet", lead="Direkt repris, overlay och FPS i spelet. Testad i GTA VI på ett kort med 8 GB. Skriven i Rust, gratis.",
               rest="resten är för spelet", yes="ja", no="nej", hours="6 tim", rows=["Fungerar på AMD", "Repris, upp till", "Overlay i spelet", "Spelar in skrivbordet", "Öppen källkod"],
               rust="Skriven i Rust", why="Ingen Electron och ingen webbläsare inuti. Gränssnittet ritas utan grafikkortet, som lämnas åt spelet."),
    "tr": dict(head="Ekran kartı belleğinin %1'inden azıyla ekran kaydı", lead="Oyunda anında tekrar, overlay ve FPS. GTA VI'da 8 GB kartla denendi. Rust ile yazıldı, ücretsiz.",
               rest="kalanı oyuna", yes="evet", no="hayır", hours="6 sa", rows=["AMD'de çalışır", "Tekrar, en fazla", "Oyun içi overlay", "Masaüstü kaydı", "Açık kaynak"],
               rust="Rust ile yazıldı", why="İçinde Electron veya tarayıcı yok. Arayüz ekran kartı olmadan çizilir, kart oyuna kalır."),
}
for lang, more in MORE.items():
    TEXTS[lang] = {**{k: v for k, v in TEXTS[lang].items()}, **more, "facts": TEXTS[lang]["rows"][:-1], "versus": more["rows"]}

CSS = (pathlib.Path(__file__).parent / "style.css").read_text()
CSS = re.sub(r"\s*([{}:;,>])\s*", r"\1", re.sub(r"\s+", " ", CSS)).replace(";}", "}").strip()

LOGO = ('<svg viewBox="0 0 32 32" width="26" height="26" fill="none" stroke="#ff1622" stroke-width="2.4" aria-hidden="true">'
        '<circle cx="16" cy="16" r="14"/><circle cx="16" cy="9" r="3.2"/><circle cx="9.9" cy="19.5" r="3.2"/><circle cx="22.1" cy="19.5" r="3.2"/></svg>')

# English lives at the root. Whoever comes there with another language of the browser goes to that page once.
GO = ('<script>try{if(!sessionStorage.b&&location.hash!="#en"){sessionStorage.b=1;var l=(navigator.language||"").slice(0,2).toLowerCase();'
      'if(%s.includes(l))location.replace(l+"/")}}catch(e){}</script>')


def path(lang):
    return "/" if lang == "en" else f"/{lang}/"


def page(n, lang):
    t, e = TEXTS[lang], html.escape
    a = {k: v[n] for k, v in APP.items()}
    up = "" if lang == "en" else "../"
    alt = "".join(f'<link rel="alternate" hreflang="{l}" href="{BASE}{path(l)}">' for l, _ in LANGS)
    alt += f'<link rel="alternate" hreflang="x-default" href="{BASE}/">'
    data = [
        {"@type": "SoftwareApplication", "name": "Bobina", "applicationCategory": "MultimediaApplication", "operatingSystem": "Windows 10, Windows 11",
         "softwareVersion": VERSION, "description": t["about"], "url": BASE + path(lang), "downloadUrl": FILE, "inLanguage": lang,
         "screenshot": f"{BASE}/img/{lang}.webp", "license": "https://opensource.org/license/mit",
         "offers": {"@type": "Offer", "price": "0", "priceCurrency": "USD"}},
        {"@type": "FAQPage", "mainEntity": [{"@type": "Question", "name": q, "acceptedAnswer": {"@type": "Answer", "text": x}} for q, x in t["faq"]]},
    ]
    langs = "".join(
        f'<li><a href="{up + (l + "/" if l != "en" else "#en")}" lang="{l}" hreflang="{l}"{" aria-current=true" if l == lang else ""}>{name}</a></li>'
        for l, name in LANGS)
    rows = "".join(f"<div><dt>{e(k)}</dt><dd>{e(v)}</dd></div>" for k, v in t["facts"])
    names = [("overlay", "panel"), ("record", "record"), ("replay", "replay"), ("save_replay", "save"), ("shot", "shot"), ("mic", "mic"), ("stats", "stats")]
    keys = "".join(
        f"<div><dt>{e(a[x])}</dt><dd>" + " ".join(f"<kbd>{e(p)}</kbd>" for p in KEYS[k].split("+")) + "</dd></div>" for x, k in names)
    y, no = t["yes"], t["no"]
    cells = [(y, no, y, y), (f'30 {a["min"]}', f'20 {a["min"]}', t["hours"], f'10 {a["min"]}'),
             (y, y, no, y), (y, y, y, no), (y, no, y, no)]
    td = lambda x: f'<td class="no">{e(x)}</td>' if x == no else f"<td>{e(x)}</td>"
    versus = "".join(f'<tr><th scope="row">{e(k)}</th>{"".join(map(td, c))}</tr>' for k, c in zip(t["versus"], cells))
    faq = "".join(f"<h3>{e(q)}</h3><p>{e(x)}</p>" for q, x in t["faq"])
    own = next(name for l, name in LANGS if l == lang)
    return f"""<!DOCTYPE html>
<html lang="{lang}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1">
<title>{e(t["title"])}</title>
<meta name="description" content="{e(t["about"])}">
<link rel="canonical" href="{BASE}{path(lang)}">
{alt}
<meta name="theme-color" content="#0e0e10">
<meta property="og:type" content="website"><meta property="og:site_name" content="Bobina">
<meta property="og:title" content="{e(t["title"])}"><meta property="og:description" content="{e(t["about"])}">
<meta property="og:url" content="{BASE}{path(lang)}"><meta property="og:image" content="{BASE}/img/{lang}.jpg">
<meta property="og:image:width" content="1200"><meta property="og:image:height" content="675">
<meta name="twitter:card" content="summary_large_image">
<link rel="icon" href="{up}favicon.ico" sizes="any"><link rel="icon" href="{up}icon.svg" type="image/svg+xml">
<link rel="preload" href="{up}inter.woff2" as="font" type="font/woff2" crossorigin>
<style>{CSS.replace("URL", up)}</style>
{GO % json.dumps([l for l, _ in LANGS if l != "en"], separators=(",", ":")) if lang == "en" else ""}
<script type="application/ld+json">{json.dumps({"@context": "https://schema.org", "@graph": data}, ensure_ascii=False, separators=(",", ":"))}</script>
</head>
<body>
<header>
<a class="logo" href="{up or "./"}{"" if lang == "en" else lang + "/"}">{LOGO}Bobina</a>
<nav><a href="{CHAT}">Fluxer</a><a href="{REPO}">GitHub</a>
<details><summary>{own}</summary><ul>{langs}</ul></details></nav>
</header>
<main>
<section class="top">
<h1>{e(t["head"]).replace("1 %", "1&nbsp;%")}</h1>
<p>{e(t["lead"])}</p>
<a class="load" href="{FILE}">{e(t["load"])}</a>
</section>
<figure class="scale">
<div><i></i></div>
<p>{e(t["rest"])}</p>
</figure>
<picture><source media="(max-width:640px)" srcset="{up}img/{lang}-m.webp" width="800" height="900"><img class="scene" src="{up}img/{lang}.webp" width="1600" height="900" loading="lazy" alt="{e(t["scene"])}"></picture>
<section class="versus">
<table>
<thead><tr><td></td><th scope="col">Bobina</th><th scope="col">NVIDIA App</th><th scope="col">OBS Studio</th><th scope="col">Xbox Game Bar</th></tr></thead>
<tbody>{versus}</tbody>
</table>
</section>
<section class="facts">
<div>
<h2>{e(t["rust"])}</h2>
<p>{e(t["why"])}</p>
<dl>{rows}</dl>
</div>
<img src="{up}img/{lang}-w.webp" width="360" height="640" loading="lazy" alt="{e(t["window"])}">
</section>
<section class="half">
<h2>{e(a["keys"])}</h2>
<dl>{keys}</dl>
</section>
<section class="faq">{faq}</section>
</main>
<footer><a class="load" href="{FILE}">{e(t["load"])}</a><a href="{REPO}">{e(t["code"])}</a><a href="{CHAT}">Fluxer</a><a href="{REPO}/releases">{VERSION}</a></footer>
</body>
</html>
"""


for n, (lang, _) in enumerate(LANGS):
    d = OUT / path(lang).strip("/")
    d.mkdir(parents=True, exist_ok=True)
    (d / "index.html").write_text(page(n, lang), encoding="utf-8")

links = "".join(f'<xhtml:link rel="alternate" hreflang="{l}" href="{BASE}{path(l)}"/>' for l, _ in LANGS) + f'<xhtml:link rel="alternate" hreflang="x-default" href="{BASE}/"/>'
(OUT / "sitemap.xml").write_text(
    '<?xml version="1.0" encoding="UTF-8"?>\n<urlset xmlns="http://www.sitemaps.org/schemas/sitemap/0.9" xmlns:xhtml="http://www.w3.org/1999/xhtml">\n'
    + "".join(f"<url><loc>{BASE}{path(l)}</loc>{links}</url>\n" for l, _ in LANGS) + "</urlset>\n")
(OUT / "robots.txt").write_text(f"User-agent: *\nAllow: /\n\nSitemap: {BASE}/sitemap.xml\n")
(OUT / "404.html").write_text(f'<!DOCTYPE html><meta charset="utf-8"><title>Bobina</title><meta http-equiv="refresh" content="0;url={BASE}/"><a href="{BASE}/">Bobina</a>\n')
(OUT / ".nojekyll").write_text("")
host = re.match(r"https://([^/]+)$", BASE)
if host and not host[1].endswith("github.io"):
    (OUT / "CNAME").write_text(host[1] + "\n")
