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
```

Sterowanie: kliknięcie w okno włącza rozglądanie myszą (Esc je wyłącza, drugi Esc zamyka okno); W A S D albo
strzałki: ruch (strzałki w lewo i w prawo obracają, gdy mysz nie jest przechwycona); Shift: szybciej; Spacja:
otwarcie drzwi, przy których się stoi, i wysłanie windy, na której albo obok której się stoi; F: latanie przez
ściany i z powrotem do chodzenia (w locie Spacja / E: w górę, C / Q: w dół); N / Page Down: następny poziom,
P / Page Up: poprzedni; R: powrót na start; F11 albo Alt+Enter: pełny ekran.

Okno otwiera się zmaksymalizowane, z `--fullscreen` od razu na pełnym ekranie. Obraz rysuje się w rozdzielczości
okna.

Chodzi się jak w grze: ściany i ukośne ściany zatrzymują, stopień wyższy niż 256 jednostek (pół komórki) też, za
niski sufit też, z każdej wysokości można zeskoczyć. Drzwi (modele `Dnnn` z pliku poziomu) jadą w górę po wciśnięciu
Spacji i zamykają się po czasie zapisanym w poziomie, kiedy nikt w nich nie stoi; część zostaje otwarta na stałe.
Windy (prostokąty komórek, model `Lnnn`, jeśli go mają) jeżdżą między dwiema wysokościami i wiozą stojącego na
nich; część wraca sama po czasie zapisanym w poziomie. Zamki i przełączniki przyjdą z logiką gry: na razie
otwierają się wszystkie drzwi, a każdą windę wysyła Spacja.

Ściany mają światła z tablicy poziomu: kolor, w jakim gra cieniuje teksturę (128 zostawia ją bez zmian, 255 prawie
podwaja), w trybie 4 osobny dla każdego narożnika. Część świateł miga: na przemian w zapisanych odstępach, losowo
albo kilka razy przy włączeniu. Tekstury animowane odtwarzają skrypty klatek
z poziomu, 30 kroków na sekundę jak w grze. Światła i animacje czekające na przełącznik stoją, dopóki przełączników
nie ma.

Tytuł okna podaje numer poziomu, tryb i komórkę, w której się stoi (przydaje się do zgłaszania miejsc).

Bez okna, do porównywania i testów: `--screenshot plik.png [--at x,y,z] [--look yaw,pitch] [--walk sekundy]
[--size 1280x720]` (`--walk` idzie naprzód, otwiera drzwi i wysyła windy po drodze; w tym czasie biegną też
światła i animacje).

## W przeglądarce internetowej

Ta sama przeglądarka poziomów działa na stronie **https://lukasz-sklad.github.io/trilogy-rs/**. Wybierasz tam obraz
płyty (`.iso`, `.dmg`, `.bin`) albo folder z grą. Pliki zostają w Twojej przeglądarce, nic nie jest wysyłane, a
strona nie zawiera danych gry. Rysuje przez WebGPU, a gdzie go nie ma, przez WebGL 2. Poziom można podać w adresie:
`?level=311`. Stronę publikuje workflow `pages` przy każdym pushu do `main`.

Budowanie u siebie (potrzebny target `wasm32-unknown-unknown` i `wasm-bindgen-cli` w wersji z `Cargo.lock`, skrypt
podpowiada polecenie):

```sh
web/build.sh                             # strona w web/dist
python3 -m http.server -d web/dist 8000  # i http://localhost:8000
```

**Prywatna wersja w kontenerze**, z Twoją kopią w środku: strona otwiera grę od razu, bez wybierania plików.

```sh
web/container.sh /ścieżka/do/obrazu.iso   # Podman (ENGINE=docker dla Dockera), potem http://localhost:7417
```

Obraz kontenera zawiera grę. Zostaje na Twoim komputerze: nie wysyłaj go do żadnego rejestru. Strona jest dostępna
tylko z tego komputera (127.0.0.1). Sam `web/Containerfile` buduje wersję bez gry.

Test na prawdziwych danych uruchamia się tylko po podaniu ścieżki (w CI danych nie ma):

```sh
TRILOGY_DATA=/ścieżka/do/obrazu.dmg cargo test -p trilogy-tools --test real_data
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
2. Przeglądarka poziomów (wgpu): chodzenie kamerą po poziomie na Decku i w przeglądarce (w toku: działa natywnie i w przeglądarce)
3. Gracz i świat: ruch, kolizje, drzwi, windy, przełączniki, przedmioty, HUD, odprawy, hasła
4. Wrogowie i walka: sprite'y, AI, bronie, pociski, Królowa
5. Dźwięk i filmy (Duck TrueMotion 1)
6. Menu, opcje, zapisy, sterowanie, paczki językowe (w tym polska)
7. Przeglądarka (WebGPU, pliki z dysku gracza), dopracowanie pod Steam Decka
8. Dane z PS1, własne mapy i tryby

## Przeglądy kodu

- **CodeRabbit** recenzuje każdy pull request przy otwarciu i przy każdym pushu (`.coderabbit.yaml`, recenzje po polsku).
- **Cotygodniowy PR zbiorczy**: workflow `weekly-review` w każdy poniedziałek otwiera PR `main → reviewed` ze wszystkim,
  co przybyło od ostatniego przeglądu. Scalaj go **zwykłym merge commitem** (nie squash ani rebase), żeby następny
  tydzień pokazywał tylko nowe zmiany.
- **Claude**: cykliczny przegląd w chmurze.

## Licencja

MIT (patrz `LICENSE`). Licencja obejmuje tylko kod tego repozytorium, nie dane gry.

*Alien Trilogy* i marka *Alien* należą do swoich właścicieli. Ten projekt nie jest z nimi związany i wymaga legalnie
posiadanej kopii gry.
