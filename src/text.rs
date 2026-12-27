//! Interface texts. The language of the system is used unless another one is chosen.

/// Code and own name of every language, in the order of the columns below.
pub const LANGS: [(&str, &str); 11] = [
    ("ru", "Русский"),
    ("uk", "Українська"),
    ("en", "English"),
    ("de", "Deutsch"),
    ("es", "Español"),
    ("pt", "Português"),
    ("fr", "Français"),
    ("it", "Italiano"),
    ("pl", "Polski"),
    ("sv", "Svenska"),
    ("tr", "Türkçe"),
];

macro_rules! texts {
    ($($name:ident: $($s:literal),* ;)*) => {
        #[derive(Default)]
        pub struct Texts { $(pub $name: &'static str,)* }
        static ROWS: &[[&str; LANGS.len()]] = &[$([$($s),*],)*];
        fn column(n: usize) -> Texts {
            let mut rows = ROWS.iter();
            Texts { $($name: rows.next().unwrap()[n],)* }
        }
    };
}

texts! {
    record: "Запись", "Запис", "Record", "Aufnahme", "Grabar", "Gravar", "Enregistrer", "Registra", "Nagrywanie", "Spela in", "Kayıt";
    stop: "Стоп", "Стоп", "Stop", "Stopp", "Detener", "Parar", "Arrêter", "Ferma", "Stop", "Stopp", "Durdur";
    key: "Клавиша", "Клавіша", "Key", "Taste", "Tecla", "Tecla", "Touche", "Tasto", "Klawisz", "Tangent", "Tuş";
    replay: "Повтор", "Повтор", "Replay", "Replay", "Repetición", "Replay", "Replay", "Replay", "Powtórka", "Repris", "Tekrar";
    save_replay: "Сохранить повтор", "Зберегти повтор", "Save replay", "Replay speichern", "Guardar repetición", "Salvar replay", "Enregistrer le replay", "Salva replay", "Zapisz powtórkę", "Spara repris", "Tekrarı kaydet";
    shot: "Снимок", "Знімок", "Screenshot", "Screenshot", "Captura", "Captura", "Capture", "Screenshot", "Zrzut ekranu", "Skärmbild", "Ekran görüntüsü";
    mic: "Микрофон", "Мікрофон", "Microphone", "Mikrofon", "Micrófono", "Microfone", "Micro", "Microfono", "Mikrofon", "Mikrofon", "Mikrofon";
    files: "Файлы", "Файли", "Files", "Dateien", "Archivos", "Arquivos", "Fichiers", "File", "Pliki", "Filer", "Dosyalar";
    empty: "Пока пусто", "Поки порожньо", "Nothing yet", "Noch nichts", "Nada todavía", "Nada ainda", "Rien pour l'instant", "Ancora niente", "Na razie pusto", "Tomt än", "Henüz boş";
    delete: "Удалить", "Видалити", "Delete", "Löschen", "Eliminar", "Excluir", "Supprimer", "Elimina", "Usuń", "Ta bort", "Sil";
    video: "Видео", "Відео", "Video", "Video", "Vídeo", "Vídeo", "Vidéo", "Video", "Wideo", "Video", "Video";
    screen: "Экран", "Екран", "Screen", "Bildschirm", "Pantalla", "Tela", "Écran", "Schermo", "Ekran", "Skärm", "Ekran";
    size: "Размер", "Розмір", "Size", "Größe", "Tamaño", "Tamanho", "Taille", "Dimensioni", "Rozmiar", "Storlek", "Boyut";
    native: "Как на экране", "Як на екрані", "Same as screen", "Wie Bildschirm", "Como la pantalla", "Igual à tela", "Comme l'écran", "Come lo schermo", "Jak ekran", "Som skärmen", "Ekranla aynı";
    rate: "Частота", "Частота", "Frame rate", "Bildrate", "Fotogramas", "Quadros", "Fréquence", "Fotogrammi", "Klatki", "Bildfrekvens", "Kare hızı";
    bitrate: "Битрейт", "Бітрейт", "Bitrate", "Bitrate", "Bitrate", "Bitrate", "Débit", "Bitrate", "Bitrate", "Bithastighet", "Bit hızı";
    up_to: "до", "до", "up to", "bis", "hasta", "até", "jusqu'à", "fino a", "do", "högst", "en fazla";
    codec: "Кодек", "Кодек", "Codec", "Codec", "Códec", "Codec", "Codec", "Codec", "Kodek", "Kodek", "Kodek";
    format: "Формат", "Формат", "Format", "Format", "Formato", "Formato", "Format", "Formato", "Format", "Format", "Biçim";
    cursor: "Курсор", "Курсор", "Cursor", "Mauszeiger", "Cursor", "Cursor", "Curseur", "Cursore", "Kursor", "Muspekare", "İmleç";
    added: "Кадры DLSS", "Кадри DLSS", "DLSS frames", "DLSS-Bilder", "Fotogramas de DLSS", "Quadros do DLSS", "Images DLSS", "Fotogrammi DLSS", "Klatki DLSS", "DLSS-bilder", "DLSS kareleri";
    length: "Длина повтора", "Довжина повтору", "Replay length", "Replay-Länge", "Duración", "Duração do replay", "Durée du replay", "Durata replay", "Długość powtórki", "Reprisens längd", "Tekrar süresi";
    audio: "Звук", "Звук", "Audio", "Ton", "Audio", "Áudio", "Son", "Audio", "Dźwięk", "Ljud", "Ses";
    system: "Звук компьютера", "Звук комп'ютера", "Computer sound", "Computerton", "Sonido del equipo", "Som do computador", "Son de l'ordinateur", "Audio del computer", "Dźwięk komputera", "Datorljud", "Bilgisayar sesi";
    device: "Устройство", "Пристрій", "Device", "Gerät", "Dispositivo", "Dispositivo", "Appareil", "Dispositivo", "Urządzenie", "Enhet", "Aygıt";
    default: "По умолчанию", "Типово", "Default", "Standard", "Predeterminado", "Padrão", "Par défaut", "Predefinito", "Domyślne", "Standard", "Varsayılan";
    separate: "Отдельные дорожки", "Окремі доріжки", "Separate tracks", "Getrennte Spuren", "Pistas separadas", "Faixas separadas", "Pistes séparées", "Tracce separate", "Osobne ścieżki", "Separata spår", "Ayrı parçalar";
    keys: "Клавиши", "Клавіші", "Keys", "Tasten", "Teclas", "Teclas", "Touches", "Tasti", "Klawisze", "Tangenter", "Tuşlar";
    overlay: "Оверлей", "Оверлей", "Overlay", "Overlay", "Overlay", "Overlay", "Overlay", "Overlay", "Nakładka", "Overlay", "Overlay";
    color: "Цвет", "Колір", "Color", "Farbe", "Color", "Cor", "Couleur", "Colore", "Kolor", "Färg", "Renk";
    opacity: "Непрозрачность", "Непрозорість", "Opacity", "Deckkraft", "Opacidad", "Opacidade", "Opacité", "Opacità", "Krycie", "Opacitet", "Opaklık";
    side: "Сторона", "Сторона", "Side", "Seite", "Lado", "Lado", "Côté", "Lato", "Strona", "Sida", "Taraf";
    left: "Слева", "Зліва", "Left", "Links", "Izquierda", "Esquerda", "Gauche", "Sinistra", "Lewa", "Vänster", "Sol";
    right: "Справа", "Справа", "Right", "Rechts", "Derecha", "Direita", "Droite", "Destra", "Prawa", "Höger", "Sağ";
    gallery: "Галерея", "Галерея", "Gallery", "Galerie", "Galería", "Galeria", "Galerie", "Galleria", "Galeria", "Galleri", "Galeri";
    badges: "Значки", "Значки", "Icons", "Symbole", "Iconos", "Ícones", "Icônes", "Icone", "Ikony", "Ikoner", "Simgeler";
    place: "Место значков", "Місце значків", "Icon position", "Symbolposition", "Posición de iconos", "Posição dos ícones", "Position des icônes", "Posizione icone", "Miejsce ikon", "Ikonernas plats", "Simge konumu";
    top_left: "Слева сверху", "Зліва зверху", "Top left", "Oben links", "Arriba a la izquierda", "Acima à esquerda", "En haut à gauche", "In alto a sinistra", "Lewy górny", "Uppe till vänster", "Sol üst";
    top_right: "Справа сверху", "Справа зверху", "Top right", "Oben rechts", "Arriba a la derecha", "Acima à direita", "En haut à droite", "In alto a destra", "Prawy górny", "Uppe till höger", "Sağ üst";
    bottom_left: "Слева снизу", "Зліва знизу", "Bottom left", "Unten links", "Abajo a la izquierda", "Abaixo à esquerda", "En bas à gauche", "In basso a sinistra", "Lewy dolny", "Nere till vänster", "Sol alt";
    bottom_right: "Справа снизу", "Справа знизу", "Bottom right", "Unten rechts", "Abajo a la derecha", "Abaixo à direita", "En bas à droite", "In basso a destra", "Prawy dolny", "Nere till höger", "Sağ alt";
    hide: "Скрывать на записи", "Ховати на записі", "Hide in recordings", "In Aufnahmen ausblenden", "Ocultar al grabar", "Ocultar na gravação", "Masquer à l'enregistrement", "Nascondi nei video", "Ukryj w nagraniach", "Dölj i inspelningar", "Kayıtta gizle";
    none: "Нет", "Немає", "None", "Keine", "Ninguna", "Nenhuma", "Aucune", "Nessuno", "Brak", "Ingen", "Yok";
    press: "Нажми клавиши", "Натисни клавіші", "Press keys", "Tasten drücken", "Pulsa las teclas", "Pressione as teclas", "Appuie sur les touches", "Premi i tasti", "Naciśnij klawisze", "Tryck på tangenter", "Tuşlara bas";
    app: "Программа", "Програма", "App", "App", "Aplicación", "Aplicativo", "Application", "App", "Aplikacja", "App", "Uygulama";
    setup: "Настройки", "Налаштування", "Settings", "Einstellungen", "Ajustes", "Configurações", "Paramètres", "Impostazioni", "Ustawienia", "Inställningar", "Ayarlar";
    language: "Язык", "Мова", "Language", "Sprache", "Idioma", "Idioma", "Langue", "Lingua", "Język", "Språk", "Dil";
    like_windows: "Как в Windows", "Як у Windows", "Same as Windows", "Wie Windows", "Como Windows", "Igual ao Windows", "Comme Windows", "Come Windows", "Jak w Windows", "Som Windows", "Windows ile aynı";
    folder: "Папка", "Папка", "Folder", "Ordner", "Carpeta", "Pasta", "Dossier", "Cartella", "Folder", "Mapp", "Klasör";
    autostart: "Запускать с Windows", "Запускати з Windows", "Start with Windows", "Mit Windows starten", "Iniciar con Windows", "Iniciar com o Windows", "Lancer avec Windows", "Avvia con Windows", "Uruchamiaj z Windows", "Starta med Windows", "Windows ile başlat";
    tray: "Сворачивать в трей", "Згортати в трей", "Close to tray", "In den Infobereich", "Cerrar a la bandeja", "Fechar para a bandeja", "Réduire dans la barre", "Riduci nel tray", "Zamykaj do zasobnika", "Minimera till fältet", "Tepsiye küçült";
    beep: "Звуки", "Звуки", "Sounds", "Signaltöne", "Sonidos", "Sons", "Sons", "Suoni", "Dźwięki", "Ljudsignaler", "Sesler";
    open: "Открыть", "Відкрити", "Open", "Öffnen", "Abrir", "Abrir", "Ouvrir", "Apri", "Otwórz", "Öppna", "Aç";
    exit: "Выход", "Вийти", "Exit", "Beenden", "Salir", "Sair", "Quitter", "Esci", "Zakończ", "Avsluta", "Çıkış";
    is_on: "Включён", "Увімкнено", "On", "An", "Activado", "Ligado", "Activé", "Attivo", "Włączony", "På", "Açık";
    is_off: "Выключен", "Вимкнено", "Off", "Aus", "Desactivado", "Desligado", "Désactivé", "Spento", "Wyłączony", "Av", "Kapalı";
    do_start: "начать", "почати", "start", "starten", "iniciar", "iniciar", "démarrer", "avvia", "rozpocznij", "starta", "başlat";
    do_stop: "остановить", "зупинити", "stop", "stoppen", "detener", "parar", "arrêter", "ferma", "zatrzymaj", "stoppa", "durdur";
    do_save: "сохранить", "зберегти", "save", "speichern", "guardar", "salvar", "enregistrer", "salva", "zapisz", "spara", "kaydet";
    do_on: "включить", "увімкнути", "turn on", "einschalten", "activar", "ligar", "activer", "attiva", "włącz", "slå på", "aç";
    do_off: "выключить", "вимкнути", "turn off", "ausschalten", "desactivar", "desligar", "désactiver", "disattiva", "wyłącz", "stäng av", "kapat";
    started: "Запись идёт", "Запис іде", "Recording", "Aufnahme läuft", "Grabando", "Gravando", "Enregistrement", "Registrazione in corso", "Nagrywanie trwa", "Spelar in", "Kaydediliyor";
    saved: "Сохранено", "Збережено", "Saved", "Gespeichert", "Guardado", "Salvo", "Enregistré", "Salvato", "Zapisano", "Sparat", "Kaydedildi";
    shot_saved: "Снимок сохранён", "Знімок збережено", "Screenshot saved", "Screenshot gespeichert", "Captura guardada", "Captura salva", "Capture enregistrée", "Screenshot salvato", "Zrzut zapisany", "Skärmbild sparad", "Görüntü kaydedildi";
    replay_on: "Повтор включён", "Повтор увімкнено", "Replay on", "Replay an", "Repetición activada", "Replay ligado", "Replay activé", "Replay attivo", "Powtórka włączona", "Repris på", "Tekrar açık";
    replay_off: "Повтор выключен", "Повтор вимкнено", "Replay off", "Replay aus", "Repetición desactivada", "Replay desligado", "Replay désactivé", "Replay spento", "Powtórka wyłączona", "Repris av", "Tekrar kapalı";
    mic_on: "Микрофон включён", "Мікрофон увімкнено", "Microphone on", "Mikrofon an", "Micrófono activado", "Microfone ligado", "Micro activé", "Microfono attivo", "Mikrofon włączony", "Mikrofon på", "Mikrofon açık";
    mic_off: "Микрофон выключен", "Мікрофон вимкнено", "Microphone off", "Mikrofon aus", "Micrófono desactivado", "Microfone desligado", "Micro désactivé", "Microfono spento", "Mikrofon wyłączony", "Mikrofon av", "Mikrofon kapalı";
    recovered: "Запись восстановлена", "Запис відновлено", "Recording recovered", "Aufnahme wiederhergestellt", "Grabación recuperada", "Gravação recuperada", "Enregistrement récupéré", "Registrazione recuperata", "Nagranie odzyskane", "Inspelning återställd", "Kayıt kurtarıldı";
    no_replay: "Повтор ещё пуст", "Повтор ще порожній", "Replay is empty", "Replay ist noch leer", "La repetición está vacía", "O replay está vazio", "Le replay est vide", "Il replay è vuoto", "Powtórka jest pusta", "Reprisen är tom", "Tekrar henüz boş";
    held: "Клавиши заняты", "Клавіші зайняті", "Keys are taken", "Tasten sind belegt", "Teclas ocupadas", "Teclas em uso", "Touches déjà prises", "Tasti occupati", "Klawisze zajęte", "Tangenterna är upptagna", "Tuşlar kullanımda";
    disable: "Отключить", "Вимкнути", "Turn off", "Ausschalten", "Desactivar", "Desligar", "Désactiver", "Disattiva", "Wyłącz", "Stäng av", "Kapat";
    disabled: "отключён", "вимкнено", "is off", "ist aus", "desactivado", "desligado", "désactivé", "disattivato", "wyłączone", "är av", "kapatıldı";
    key_busy: "Клавиша занята", "Клавіша зайнята", "Key is taken", "Taste ist belegt", "Tecla ocupada", "Tecla em uso", "Touche déjà prise", "Tasto occupato", "Klawisz zajęty", "Tangenten är upptagen", "Tuş kullanımda";
    gpu: "Видеокарта", "Відеокарта", "Graphics card", "Grafikkarte", "Tarjeta gráfica", "Placa de vídeo", "Carte graphique", "Scheda video", "Karta graficzna", "Grafikkort", "Ekran kartı";
    auto: "Авто", "Авто", "Auto", "Automatisch", "Automática", "Automática", "Auto", "Automatica", "Auto", "Automatiskt", "Otomatik";
    games: "Папки по играм", "Папки за іграми", "Folder per game", "Ordner je Spiel", "Carpeta por juego", "Pasta por jogo", "Dossier par jeu", "Cartella per gioco", "Folder dla każdej gry", "Mapp per spel", "Oyuna göre klasör";
    stats: "Статистика", "Статистика", "Statistics", "Statistik", "Estadísticas", "Estatísticas", "Statistiques", "Statistiche", "Statystyki", "Statistik", "İstatistikler";
    where_: "Место", "Місце", "Position", "Position", "Posición", "Posição", "Position", "Posizione", "Miejsce", "Plats", "Konum";
    updates: "Автообновление", "Автооновлення", "Automatic updates", "Automatische Updates", "Actualización automática", "Atualização automática", "Mises à jour automatiques", "Aggiornamenti automatici", "Automatyczne aktualizacje", "Automatiska uppdateringar", "Otomatik güncelleme";
    fresh: "Новая версия", "Нова версія", "New version", "Neue Version", "Nueva versión", "Nova versão", "Nouvelle version", "Nuova versione", "Nowa wersja", "Ny version", "Yeni sürüm";
    update: "Обновить", "Оновити", "Update", "Aktualisieren", "Actualizar", "Atualizar", "Mettre à jour", "Aggiorna", "Aktualizuj", "Uppdatera", "Güncelle";
    install: "Установить", "Встановити", "Install", "Installieren", "Instalar", "Instalar", "Installer", "Installa", "Zainstaluj", "Installera", "Yükle";
    desktop: "Ярлык на рабочем столе", "Ярлик на робочому столі", "Desktop shortcut", "Verknüpfung auf dem Desktop", "Acceso directo en el escritorio", "Atalho na área de trabalho", "Raccourci sur le bureau", "Collegamento sul desktop", "Skrót na pulpicie", "Genväg på skrivbordet", "Masaüstü kısayolu";
    kept: "Записи останутся", "Записи залишаться", "Recordings are kept", "Aufnahmen bleiben erhalten", "Las grabaciones se conservan", "As gravações serão mantidas", "Les enregistrements sont conservés", "Le registrazioni restano", "Nagrania zostaną", "Inspelningarna finns kvar", "Kayıtlar korunur";
    save: "Сохранить", "Зберегти", "Save", "Speichern", "Guardar", "Salvar", "Enregistrer", "Salva", "Zapisz", "Spara", "Kaydet";
    cancel: "Отмена", "Скасувати", "Cancel", "Abbrechen", "Cancelar", "Cancelar", "Annuler", "Annulla", "Anuluj", "Avbryt", "İptal";
    text: "Текст", "Текст", "Text", "Text", "Texto", "Texto", "Texte", "Testo", "Tekst", "Text", "Metin";
    sticker: "Стикер", "Стікер", "Sticker", "Sticker", "Sticker", "Sticker", "Sticker", "Sticker", "Naklejka", "Klistermärke", "Çıkartma";
    picture: "Картинка", "Зображення", "Picture", "Bild", "Imagen", "Imagem", "Image", "Immagine", "Obraz", "Bild", "Resim";
    media: "Медиа", "Медіа", "Media", "Medien", "Medios", "Mídia", "Médias", "Media", "Media", "Media", "Medya";
    import: "Импорт", "Імпорт", "Import", "Import", "Importar", "Importar", "Importer", "Importa", "Importuj", "Importera", "İçe aktar";
    turn: "Поворот", "Поворот", "Rotation", "Drehung", "Rotación", "Rotação", "Rotation", "Rotazione", "Obrót", "Rotation", "Döndürme";
    scale: "Масштаб", "Масштаб", "Scale", "Skalierung", "Escala", "Escala", "Échelle", "Scala", "Skala", "Skala", "Ölçek";
    original: "Исходное", "Вихідне", "Original", "Original", "Original", "Original", "Original", "Originale", "Oryginał", "Original", "Orijinal";
    stickers: "Стикеры", "Стікери", "Stickers", "Sticker", "Stickers", "Stickers", "Stickers", "Sticker", "Naklejki", "Klistermärken", "Çıkartmalar";
    e_gpu: "Видеокарта не подходит", "Відеокарта не підходить", "Graphics card not supported", "Grafikkarte nicht unterstützt", "Tarjeta gráfica no compatible", "Placa de vídeo não suportada", "Carte graphique non prise en charge", "Scheda video non supportata", "Nieobsługiwana karta graficzna", "Grafikkortet stöds inte", "Ekran kartı desteklenmiyor";
    e_driver: "Обнови драйвер видеокарты", "Онови драйвер відеокарти", "Update the graphics driver", "Grafiktreiber aktualisieren", "Actualiza el driver gráfico", "Atualize o driver de vídeo", "Mets à jour le pilote graphique", "Aggiorna il driver video", "Zaktualizuj sterownik karty", "Uppdatera grafikdrivrutinen", "Ekran kartı sürücüsünü güncelle";
    e_codec: "Видеокарта не умеет этот кодек", "Відеокарта не вміє цей кодек", "Codec not supported by this card", "Codec wird nicht unterstützt", "Códec no compatible", "Codec não suportado", "Codec non pris en charge", "Codec non supportato", "Karta nie obsługuje kodeka", "Kodeken stöds inte", "Kodek desteklenmiyor";
    e_screen: "Экран недоступен", "Екран недоступний", "Screen unavailable", "Bildschirm nicht verfügbar", "Pantalla no disponible", "Tela indisponível", "Écran indisponible", "Schermo non disponibile", "Ekran niedostępny", "Skärmen är otillgänglig", "Ekran kullanılamıyor";
    e_disk: "Мало места на диске", "Мало місця на диску", "Low disk space", "Zu wenig Speicherplatz", "Poco espacio en disco", "Pouco espaço em disco", "Espace disque insuffisant", "Poco spazio su disco", "Mało miejsca na dysku", "Lite diskutrymme", "Disk alanı az";
    e_write: "Не удалось записать файл", "Не вдалося записати файл", "Could not write the file", "Datei nicht geschrieben", "No se pudo guardar", "Falha ao gravar o arquivo", "Écriture impossible", "Impossibile salvare il file", "Nie udało się zapisać", "Kunde inte skriva filen", "Dosya yazılamadı";
    e_read: "Файл не открывается", "Файл не відкривається", "Could not open the file", "Datei lässt sich nicht öffnen", "No se pudo abrir el archivo", "Não foi possível abrir o arquivo", "Impossible d'ouvrir le fichier", "Impossibile aprire il file", "Nie można otworzyć pliku", "Filen kunde inte öppnas", "Dosya açılamadı";
    e_other: "Не получилось", "Не вийшло", "Something went wrong", "Hat nicht geklappt", "Algo salió mal", "Algo deu errado", "Ça n'a pas marché", "Qualcosa è andato storto", "Coś poszło nie tak", "Något gick fel", "Bir sorun oluştu";
    sec: "сек", "с", "s", "s", "s", "s", "s", "s", "s", "s", "sn";
    min: "мин", "хв", "min", "min", "min", "min", "min", "min", "min", "min", "dk";
    mbit: "Мбит", "Мбіт", "Mbps", "Mbit", "Mbps", "Mbps", "Mbit", "Mbps", "Mb/s", "Mbit", "Mbps";
    mb: "МБ", "МБ", "MB", "MB", "MB", "MB", "Mo", "MB", "MB", "MB", "MB";
    gb: "ГБ", "ГБ", "GB", "GB", "GB", "GB", "Go", "GB", "GB", "GB", "GB";
}

impl Texts {
    pub fn span(&self, sec: u32) -> String {
        if sec < 60 {
            format!("{sec} {}", self.sec)
        } else {
            format!("{} {}", sec / 60, self.min)
        }
    }

    pub fn bytes(&self, b: u64) -> String {
        let mb = b as f64 / 1_048_576.0;
        if mb >= 1024.0 {
            format!("{:.1} {}", mb / 1024.0, self.gb)
        } else if mb >= 10.0 {
            format!("{mb:.0} {}", self.mb)
        } else {
            format!("{mb:.1} {}", self.mb)
        }
    }
}

pub fn clock(sec: u64) -> String {
    let (h, m, s) = (sec / 3600, sec / 60 % 60, sec % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The texts for a language code; an unknown or empty one means the language of the system.
pub fn pick(code: &str) -> &'static Texts {
    static ALL: std::sync::OnceLock<Vec<Texts>> = std::sync::OnceLock::new();
    let all = ALL.get_or_init(|| (0..LANGS.len()).map(column).collect());
    let at = |c: &str| LANGS.iter().position(|l| l.0 == c);
    &all[at(code).or_else(|| at(system())).unwrap_or(2)]
}

#[cfg(windows)]
fn system() -> &'static str {
    match unsafe { windows::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff {
        // Russian, Belarusian, Kazakh
        0x19 | 0x23 | 0x3f => "ru",
        0x22 => "uk",
        0x07 => "de",
        0x0a => "es",
        0x16 => "pt",
        0x0c => "fr",
        0x10 => "it",
        0x15 => "pl",
        0x1d => "sv",
        0x1f => "tr",
        _ => "en",
    }
}

#[cfg(not(windows))]
fn system() -> &'static str {
    "ru"
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_language_is_complete_and_in_its_column() {
        assert!(ROWS.iter().flatten().all(|s| !s.is_empty()));
        assert_eq!(pick("ru").language, "Язык");
        assert_eq!(pick("uk").language, "Мова");
        assert_eq!(pick("sv").language, "Språk");
        assert_eq!(pick("tr").gb, "GB");
    }
}
