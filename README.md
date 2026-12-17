# trilogy-rs

Własny silnik w Rust do gry *Alien Trilogy* (Probe/Acclaim, 1996). Celem jest uruchamianie gry z **Twojej własnej
kopii** na Linuksie (w tym Steam Decku), Windowsie, macOS i w przeglądarce (WebGPU). Grafika idzie przez
[wgpu](https://wgpu.rs): Vulkan na Linuksie, DX12 na Windowsie, Metal na macOS, WebGPU/WebGL2 w przeglądarce.

> **Repozytorium nie zawiera i nigdy nie będzie zawierać plików gry.** Program czyta je z Twojej kopii (płyta,
> obraz płyty albo zainstalowany folder). Nie commituj danych gry ani niczego, co z nich wyeksportowano: `.gitignore`
> blokuje typowe rozszerzenia, a katalogi `data/` i `out/` są na to przeznaczone.

Logika gry jest pisana od nowa na podstawie obserwacji oryginału i formatów plików. Nie jest tłumaczeniem kodu
z innych projektów.

## Obsługiwane dane

| Wydanie | Stan |
| --- | --- |
| PC (DOS) 1996: płyta, obraz `.iso`/`.dmg`, arkusz cue (np. `.dat`), zainstalowany folder | odczyt wszystkich plików |
| PlayStation (BIN/CUE) | czytnik obrazów obsługuje sektory 2352 B; formaty PS1 w planach |

## Budowanie

Wymaga Rusta 1.88 lub nowszego.

```sh
cargo build --release
cargo test --workspace
```

## Narzędzia

`DANE` to folder z grą, obraz płyty albo jego arkusz cue.

```sh
cargo run --release -p trilogy-tools -- ls DANE           # lista plików gry
cargo run --release -p trilogy-tools -- scan DANE         # każdy plik odczytany swoim parserem, podsumowanie
cargo run --release -p trilogy-tools -- info DANE GFX/FONT1GFX.BND
cargo run --release -p trilogy-tools -- export DANE out   # tekstury i palety → PNG, dźwięki → WAV, teksty → UTF-8
cargo run --release -p trilogy-tools -- cat DANE SECT11/L111LEV.MAP > out/L111LEV.MAP   # surowy plik
```

## Przeglądarka poziomów

```sh
cargo run --release -p trilogy-viewer -- DANE                # od pierwszego poziomu
cargo run --release -p trilogy-viewer -- DANE --level 311    # wybrany poziom
cargo run --release -p trilogy-viewer -- DANE --level 111 --cell 39,100   # i komórka, w której się zaczyna
cargo run --release -p trilogy-viewer                        # kopia znaleziona sama albo zapamiętana
```

Pierwsze zbudowanie trwa kilka minut: wersja `--release` jest optymalizowana jako całość (szybsza i mniejsza).

Bez podanej ścieżki program sam szuka Twojej kopii: najpierw tej użytej ostatnio, potem na Pulpicie, w Pobranych,
Dokumentach i `~/Games`, w reszcie katalogu domowego, na karcie pamięci i pendrive'ach. Znalezioną albo podaną ścieżkę
zapamiętuje w `~/.config/trilogy-rs/game`.

Jeśli nie znajdzie żadnej, okno otwiera się z menu, w którym ją wskazujesz: po lewej miejsca (katalog domowy, typowe
foldery, karta pamięci i pendrive'y, cały dysk), po prawej zawartość folderu, czyli foldery, obrazy płyt i arkusze
cue. Folder z grą otwiera się wierszem „Otwórz ten folder”. Menu działa myszą, klawiaturą i padem, więc także w trybie
gry na SteamOS, gdzie systemowe okno wyboru pliku się nie pojawia. Ten sam ekran otwiera O albo ☰ (Start) na padzie,
żeby wybrać inną kopię, a `--choose` od razu przy starcie. W menu: strzałki albo krzyżak i lewa gałka: wybór (w lewo
i w prawo między miejscami a folderem); Enter albo A: otwórz; Backspace albo B: folder wyżej; Esc albo ☰: powrót do
gry. Teksty menu są po polsku, gdy system jest po polsku, a po angielsku w pozostałych przypadkach.

Sterowanie: kliknięcie w okno włącza rozglądanie myszą, a lewy przycisk myszy (gdy rozglądanie jest włączone)
albo Ctrl strzela, prawy przycisk myszy albo G rzuca granat / ładunek (Esc wyłącza rozglądanie, drugi Esc zamyka
okno); W A S D albo
strzałki: ruch (strzałki w lewo i w prawo obracają, gdy mysz nie jest przechwycona); Shift: szybciej; Spacja:
użycie przełącznika albo drzwi przed sobą; L: lampa na ramię albo gogle noktowizyjne; F: latanie przez
ściany i z powrotem do chodzenia (w locie Spacja / E: w górę, C / Q: w dół); N / Page Down: następny poziom,
P / Page Up: poprzedni; R: powrót na start; 1–5: broń (pistolet, strzelba, karabin pulsacyjny, miotacz ognia,
smartgun, jeśli ją masz); F5: zapis gry, F9: wczytanie zapisanej; O: menu z wyborem kopii gry; F11 albo Alt+Enter:
pełny ekran; M: muzyka włączona/wyłączona.

Pad (także w przeglądarce): lewa gałka: ruch (jak mocno wychylona, tak szybko); prawa gałka: rozglądanie (wciśnięta:
lampa / gogle); prawy spust: strzał; A: przełączniki
i drzwi (w locie: w górę); B: w locie w dół; X: następna broń; Y: latanie i chodzenie; LB / RB: poprzedni / następny
poziom; lewy spust
albo wciśnięta lewa gałka: szybciej; Back / Select: zapis i wczytanie gry; ☰ (Start): menu z wyborem kopii gry (w
przeglądarce: pełny ekran); krzyżak jak strzałki (góra / dół: ruch, lewo / prawo: obrót).

**Steam Controller** (i inne kontrolery Valve) bez Steama zaczyna jako klawiatura i mysz: krzyżak wysyła strzałki,
a gałki i przyciski nie robią nic. Przytrzymaj chwilę ☰ (Start): kontroler przełączy się w tryb pada i działa jak
każdy pad (ponowne przytrzymanie przywraca klawiaturę i mysz). Uruchomiony ze Steama działa przez Steam Input w
układzie „Gamepad”, a prawy trackpad działa wtedy jak prawa gałka. Przeglądarkę poziomów dodaje się do Steama przez
*Gry → Dodaj grę spoza Steam do biblioteki…* (plik `target/release/trilogy-viewer`; kopię gry znajdzie sam albo
wskażesz ją w menu, a możesz też podać jej ścieżkę w *Opcjach uruchamiania*).

Okno otwiera się zmaksymalizowane, z `--fullscreen` od razu na pełnym ekranie. Obraz rysuje się w rozdzielczości
okna.

Chodzi się jak w grze: ściany i ukośne ściany zatrzymują, stopień wyższy niż 256 jednostek (pół komórki) też, za
niski sufit też, z każdej wysokości można zeskoczyć. Drzwi (modele `Dnnn` z pliku poziomu) jadą w górę i zamykają
się po czasie zapisanym w poziomie, kiedy nikt w nich nie stoi; część zostaje otwarta na stałe. Windy (prostokąty
komórek, model `Lnnn`, jeśli go mają) jeżdżą między dwiema wysokościami i wiozą stojącego na nich; część wraca sama
po czasie zapisanym w poziomie.

Co się dzieje w poziomie, mówią jego akcje: łańcuchy poleceń, które uruchamia wejście na komórkę albo użycie
przełącznika czy drzwi. Przełączniki na ścianach (modele z `GFX/OBJ3D.BND`, tekstury z `LANGUAGE/PNL0GFX?.BND`, w
trzeciej sekcji obce z `PNL1GFX?`) czekają z migającym czerwonym światłem, a po wciśnięciu świecą. Drzwi z zamkiem
otwierają się dopiero wtedy, gdy przełączniki dadzą im tyle wciśnięć, ile potrzebują; drzwi bez zamka otwierają się
od razu. Windy jadą, gdy przełącznik je wyśle, światła i tekstury animowane czekające na przełącznik ruszają po jego
wciśnięciu.

Wyjście z poziomu kończy misję. Misje idą w kolejności odpraw z płyty (`LANGUAGE/MISSION?.TXT`), a gra ocenia, ile
zrobiono z tego, czego misja wymaga: włączonych paneli, otwartych zamków, uruchomionych wind, zebranych
identyfikatorów, zabitych wrogów, zniszczonych skrzyń, beczek i zapór oraz zamkniętych wentów. Kto zrobi dość (w
pierwszych misjach 16%, potem 26%, na końcu 46%), idzie do następnej; kto za mało, zaczyna misję od nowa, z tym, co
miał na jej początku. Z 85% gra wpuszcza do misji dodatkowej na czas (30 do 60 sekund), która kończy się wyjściem
albo z upływem czasu; pozostałe sekundy widać w lewym górnym rogu, zielone, a od 17 migające na czerwono i żółto.
Na następny poziom przechodzą zdrowie, pancerz, broń, amunicja, granaty i ładunki; baterie, lampy, gogle,
identyfikatory i mapa zostają na poprzednim. Wszystko liczy się na bieżąco, tak jak w grze; identyfikatory, które
wypadają tylko ze skrzyń i z wrogów, liczą się w sumie, dopóki ktoś może je wypuścić. Poziomy spoza kampanii
(np. `9xx`) nigdzie nie prowadzą.

Po misji gra pokazuje ocenę, jak na PC: na tle menu (`GFX/LOGOSGFX.BND`) trzy wiersze, czyli zabici obcy, odkryte
sekretne miejsca i wykonana część misji, każdy z procentem liczonym w górę i paskiem w barwach od czerwieni do
zieleni (czcionka i ramka paska z `GFX/FONT1GFX.BND`, barwy z `PALS/NEWFONT.PAL`, napisy z tabeli tekstów gry).
Gdy wszystko się doliczy, dowolny klawisz albo przycisk pada prowadzi dalej (poza Esc, F11, Alt+Enter i ☰, które
robią to, co zwykle). Sekretne miejsce odkrywa się, wchodząc na nie. Procent zabitych obcych odzwierciedla wrogów
zabitych w misji. Po misjach dodatkowych i kilku innych, po których gra nie ocenia, oceny nie ma.

Przed każdą misją kampanii jest odprawa, jak w grze na PC: obraz rozdziału (`GFX/COLONY.BND`, `PRISHOLD.BND`,
`BONESHIP.BND`), nagłówki z tabeli tekstów gry i tekst misji z `LANGUAGE/MISSION?.TXT` w języku paneli, pisany ich
małą czcionką. Poziom wczytuje się pod odprawą; potem dowolny klawisz albo przycisk pada (poza tymi samymi) zaczyna
misję. Odprawy nie ma przy przełączaniu poziomów (N/P) ani przy starcie od razu w wybranej komórce.

Grę zapisuje się jak na PC, w dziesięciu miejscach (F5 albo Back / Select na padzie; F9 od razu do wczytywania).
Zapis zachowuje misję, w której jesteś, i to, co niesiesz (zdrowie, pancerz, broń z amunicją, granaty, ładunki); po
wczytaniu misja zaczyna się od początku, z odprawą. Strzałki albo krzyżak wybierają miejsce, w lewo / w prawo
przełącza między zapisem i wczytywaniem, Enter albo A nadaje miejscu nazwę (do 20 liter, cyfr i spacji; na start
numer poziomu albo dotychczasowa nazwa), a drugi Enter zapisuje. Esc albo B wychodzi. Pliki mają format gry z PC
(`TRIL.SG0`–`TRIL.SG9`), więc zapisy z wersji DOS-owej też się wczytają: na Linuksie leżą w
`~/.local/share/trilogy-rs/`, na Windowsie w `%APPDATA%\trilogy-rs\`, a w przeglądarce w jej pamięci dla tej strony.

Przedmioty (modele z `GFX/PICKMOD.BND`, tekstury z `GFX/PICKGFX.BND`) leżą na środku swoich komórek i powoli się
obracają: broń, amunicja, baterie, apteczki, pancerze i reszta. Podnosi się je, przechodząc obok, ale tylko te, które
się przydadzą: amunicji ponad zapas, apteczki przy pełnym zdrowiu czy słabszego pancerza gra nie zabiera. Część
przedmiotów pojawia się dopiero, gdy akcje poziomu je wywołają, albo gdy zniszczona skrzynia czy pokonany wróg je
upuści. Skrzynie, beczki, zapory, okna i kraty (modele z `GFX/OBJ3D.BND`, zapory to ściany mapy) stoją w swoich
komórkach, blokują je i strzały, a po zniszczeniu znikają po chwili, uwalniając komórki i wypuszczając ukrytą
zawartość; beczka wybucha i razi to, co stoi wokół, a po zniszczeniu zostaje dym (po wybuchu ogień), po oknach
odłamki szkła. Dziewięciomilimetrowy pistolet odbija się od beczek, a wzmocnionych zapór nie ruszą żadne pociski —
tylko wybuch beczki albo ładunku sejsmicznego. Wenty pary i ognia zamyka się zaworami, które liczą się do misji;
rozbity przewód dmucha dalej (strzał nie liczy się do misji): para odbiera 5, ogień 10 punktów, gdy gracz jest w
drodze podmuchu (wentyl podłogowy pary dmucha co 3 takty, pozostałe co 2). Broń dodatkowa: G albo prawy przycisk
myszy rzuca granat karabinu pulsacyjnego (z nim w ręku) albo
ładunek sejsmiczny (z każdą inną bronią); leci łukiem i wybucha, gdzie trafi lub spadnie. Dźwięk: gra ładuje bank poziomu z `SFX/<poziom>SFX.TXT` (broń, drzwi, podnoszenia, wybuchy, okrzyki
stworów) i gra go na wyjściu systemowym; rozbite wentyle szumią i buczą przestrzennie, strzały ucina własny ogon
(najpierw na sekundę uruchom w systemie dźwięk, bo inaczej gra jest niema). Muzyka to ścieżki CD z płyty: gra najpierw szuka plików OGG Vorbis `Music/alien-NN.ogg` (albo `alien-NN.ogg`), a następnie zgodnych ripów PCM WAV `Music/trackNN.wav` (albo `trackNN.wav`). Odtwarza i zapętla ścieżkę przypisaną do poziomu w oryginalnej tabeli; M włącza i wyłącza muzykę. Działa również w przeglądarce. Nagłówki OGG są walidowane przed dekodowaniem, a rozmiary struktur kodeka i zdekodowanego PCM mają limity.

Przełączniki na baterie
zużywają jedną baterię; gdy ich akcja się nie uda
(np. winda jest w drodze), bateria wraca. Hipo leczy co najmniej do 100 i daje 30 s nietykalności (kolejne odnawia
licznik). Buty ochronne dają
po 30 s ochrony przed szkodliwymi podłogami i dodają się do czasu; szkodliwe podłogi (stojąc na nich) odbierają 5, 10
albo 1 punkt na sekundę najpierw z pancerza, a potem ze zdrowia, natomiast śmiertelna podłoga (rodzaj 10) zabija
zawsze — po śmierci misja zaczyna się od nowa z ekwipunkiem z jej początku. Klawisz `L` (albo wciśnięta prawa gałka)
włącza lampę na ramię (60 s żółtego światła) albo gogle noktowizyjne (90 s niebiesko-zielonego światła; jak w oryginale,
po zgaśnięciu zostawiają lekki odcień do końca poziomu). Poziom wybrany z listy (N i P, `--level`) gracz zaczyna jak w
nowej grze: pełne zdrowie i pistolet z zapasowymi magazynkami.

Broń w ręku (sprite'y z `GFX/MM9.B16`, `SHOTGUN.B16`, `PULSE.B16`, `FLAME.B16`, `SMART.B16`) widać na dole ekranu za
panelami: strzela lewym przyciskiem myszy (przy rozglądaniu), klawiszem Ctrl albo prawym spustem pada, zużywa amunicję
(karabin pulsacyjny strzela serią po 3 pociski), wywołuje krótki błysk wystrzału, automatycznie przeładowuje z zapasowych
magazynków albo przełącza się na kolejną załadowaną broń (gdy skończy się cała amunicja, pistolet dostaje ostatni
awaryjny nabój), rani wrogów zależnie od wybranej broni, a trafienie w komórkę z akcją wyzwalaną strzałem
(`BY_SHOT`) ją uruchamia.

Przeciwnicy (14 rodzajów z `NME/*.B16`: jaja, facehuggery, ksenomorfy i osobniki na sufitach, ludzie i mutanty z bronią
palną) wyświetlają się jako trójwymiarowe billboardy w korytarzach i pojawiają się od razu albo po wyzwoleniu
akcji poziomu (`ENEMY`). Kiedy zobaczą gracza w linii wzroku, ruszają w pościg (te z sufitu zeskakują na podłogę) i
atakują wręcz lub z dystansu, zadając obrażenia graczowi. Trafienia wywołują animację bólu, a po zejściu zdrowia do
zera — animację śmierci i doliczenie zabójstwa do wyniku oraz celów misji.

Nad poziomem są panele gry (z `LANGUAGE/PNL0GFX?.BND`, w trzeciej sekcji `PNL1`): u góry po prawej zdrowie, pod
nim ładunki (z karabinem pulsacyjnym w ręku: granaty), pancerz oraz pozostałe sekundy butów i hipo, na dole po lewej
amunicja broni w ręku (z zapasowymi magazynkami), a na dole po prawej wykrywacz ruchu z falą skanowania i pobliskimi
żywymi wrogami (jaśniejsze punkty dla poruszających się przeciwników i kolonistów, cichsze dla stojących; uśpione jaja
nie dają sygnału). Obraz ma rozmiar ekranu gry, 320×240, powiększony o całe piksele tyle razy, ile mieści
wysokość okna; to, co z lewej, trzyma się lewej krawędzi, a to, co z prawej, prawej. Komunikaty, które gra pokazuje
(co się podniosło, że przełącznik potrzebuje baterii, że zamek drzwi dostał naciśnięcie albo drzwi się otwierają),
są na ekranie jej słowami i jej czcionką, w języku plików kopii (systemu, jeśli kopia go ma, inaczej po angielsku),
po kolei, do czterech naraz. Resztę (np. że drzwi otwiera tylko przełącznik) przeglądarka pisze po angielsku do
terminala albo konsoli przeglądarki. Kolor świateł w panelach jest na razie nasz.

Ściany mają światła z tablicy poziomu: kolor, w jakim gra cieniuje teksturę (128 zostawia ją bez zmian, 255 prawie
podwaja), w trybie 4 osobny dla każdego narożnika. Część świateł miga: na przemian w zapisanych odstępach, losowo
albo kilka razy przy włączeniu. Tekstury animowane odtwarzają skrypty klatek
z poziomu, 30 kroków na sekundę jak w grze. Światła i animacje czekające na przełącznik stoją, dopóki ktoś go nie
wciśnie.

Tytuł okna podaje numer poziomu, tryb i komórkę, w której się stoi (przydaje się do zgłaszania miejsc).

Bez okna, do porównywania i testów: `--screenshot plik.png [--at x,y,z] [--look yaw,pitch] [--walk sekundy]
[--size 1280x720]` (`--walk` idzie naprzód, używa po drodze przełączników i drzwi i podnosi przedmioty; w tym
czasie biegną też światła, animacje i windy). Z `--choose` zrzut pokazuje menu wyboru kopii zamiast poziomu,
z `--briefing` odprawę, z `--saves` zapis gry, a z `--assessment` ocenę misji, już doliczoną (po `--walk`, które
doszło do wyjścia: ocenę tej misji).

## AppImage (Linux, SteamOS)

Cały program w jednym pliku `trilogy-rs-WERSJA-x86_64.AppImage`, do pobrania z
[GitHub Releases](https://github.com/lukasz-sklad/trilogy-rs/releases). Nie zawiera gry. Po pobraniu nadaj mu prawo
uruchamiania (`chmod +x` albo we właściwościach pliku) i uruchom: Twoją kopię znajdzie sam, tak jak wyżej, a jeśli
jej nie znajdzie, wskażesz ją w menu (albo podasz jej ścieżkę po nazwie pliku). Do Steama (także w trybie gry) dodaje się go przez *Gry → Dodaj grę spoza Steam do
biblioteki…*. Aktualizuje się z GitHub Releases narzędziami do AppImage (na przykład Gear Lever albo AppImageUpdate),
które pobierają tylko zmienione części pliku.

Budowanie u siebie: `packaging/appimage.sh` (potrzebny `curl`: skrypt raz pobiera `appimagetool`).

### AppImage z Twoją grą

Gdy gra działa z AppImage, menu (O albo ☰) ma wiersz *Stwórz AppImage z grą*. Zapisuje on obok plik
`trilogy-rs-with-game-x86_64.AppImage`, w którym jest ten sam program i pliki Twojej kopii gry, więc do grania wystarczy
już tylko on (dobry do Steama: jedna pozycja, bez szukania płyty). To samo bez okna:
`./trilogy-rs-WERSJA-x86_64.AppImage --make-appimage [ścieżka/do/kopii]`.

Ten plik jest tylko dla Ciebie: jest w nim Twoja kopia gry, więc nie udostępniaj go nikomu i nigdzie go nie wysyłaj.
Narzędzia do aktualizacji AppImage go nie zmienią (usuwamy z niego informację o aktualizacjach, żeby nie podmieniły go na
wersję bez gry). Nową wersję robi się tak samo: z nowego AppImage bez gry.

## W przeglądarce internetowej

Ta sama przeglądarka poziomów działa na stronie **https://lukasz-sklad.github.io/trilogy-rs/**. Wybierasz tam obraz
płyty (`.iso`, `.dmg`, `.bin`) albo folder z grą. Pliki zostają w Twojej przeglądarce, nic nie jest wysyłane, a
strona nie zawiera danych gry. Rysuje przez WebGPU, a gdzie go nie ma, przez WebGL 2. Poziom i komórkę, w której się zaczyna,
można podać w adresie: `?poziom=111&komorka=39,100` (albo `level` i `cell`; zamiast `=` może być `:`, a między
liczbami komórki `.` albo `-`). Numer komórki, w której się stoi, pokazuje tytuł karty. W komórce, w której nie da się
stanąć, zaczyna się w locie. Stronę publikuje workflow `pages` przy każdym pushu do `main`.

Budowanie u siebie (potrzebny target `wasm32-unknown-unknown` i `wasm-bindgen-cli` w wersji z `Cargo.lock`, skrypt
podpowiada polecenie):

```sh
web/build.sh                             # strona w web/dist
python3 -m http.server -d web/dist 8000  # i http://localhost:8000
```

## Struktura

| Crate | Zawartość |
| --- | --- |
| `crates/formats` | parsery formatów (kontenery IFF, strony tekstur PSXT, banki sprite'ów i modeli, poziomy, palety VGA, tablice cieniowania, dźwięki, teksty CP850). Czyste funkcje na bajtach, budują się też do wasm32 |
| `crates/vfs` | skąd pochodzą pliki: folder, obraz ISO 9660 (sektory 2048 i 2352), arkusz cue, pamięć (przeglądarka) |
| `crates/tools` | `trilogy-tools`: lista, sprawdzanie i eksport danych |
| `crates/viewer` | `trilogy-viewer`: przeglądarka poziomów (wgpu: Vulkan, DX12, Metal; w przeglądarce WebGPU i WebGL 2) |
| `web` | strona z przeglądarką poziomów (WebAssembly), skrypt budowania i kontener |

## Plan

0. Szkielet repozytorium, CI (Linux, Windows, wasm32) ✅
1. Odczyt danych z obrazu płyty, eksport do PNG/WAV ✅
2. Przeglądarka poziomów (wgpu): chodzenie kamerą po poziomie na Decku i w przeglądarce, światła, animowane tekstury, drzwi, windy, pad ✅
3. Gracz i świat: ruch, kolizje, drzwi, windy, przełączniki, przedmioty, HUD, odprawy, zapis gry
4. Wrogowie i walka: sprite'y, AI, bronie, pociski, Królowa
5. Dźwięk i filmy (Duck TrueMotion 1)
6. Menu, opcje, zapisy, sterowanie, paczki językowe (w tym polska)
7. Dopracowanie pod Steam Decka i przeglądarkę (cała gra, nie tylko poziomy)
8. Dane z PS1, własne mapy i tryby

## Licencja

MIT (patrz `LICENSE`). Licencja obejmuje tylko kod tego repozytorium, nie dane gry.

*Alien Trilogy* i marka *Alien* należą do swoich właścicieli. Ten projekt nie jest z nimi związany i wymaga legalnie
posiadanej kopii gry.
