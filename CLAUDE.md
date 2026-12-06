# trilogy-rs: jak tu pracujemy

Dokumentacja dla nas: właściciela repozytorium i Claude Code (który czyta ją na początku każdej pracy). README jest
dla graczy i osób z zewnątrz; to, co dotyczy tylko naszej pracy, jest tutaj.

## Projekt

- Własna implementacja *Alien Trilogy* w Rust + wgpu. `Alien-Trilogy-Remastered` (obok repozytorium) służy tylko do
  sprawdzania, jak gra się zachowuje i jak wyglądają formaty plików: nigdy nie przenosimy stamtąd kodu.
- Gra ma działać z własnej kopii gracza na Linuksie (w tym SteamOS), Windowsie, macOS i w przeglądarce.
- Rozmawiamy, piszemy opisy PR-ów i tę dokumentację po polsku. Kod, komentarze w kodzie i commity: po angielsku.

## Dane gry

- Nigdy nie commitujemy danych gry, obrazów płyt ani niczego z nich wyeksportowanego (PNG, WAV, zrzuty ekranu).
  Repozytorium jest publiczne i czytają je zewnętrzne usługi (CodeRabbit). `.gitignore` blokuje typowe rozszerzenia,
  `data/` i `out/` są na pliki lokalne.
- Testy używają tylko danych syntetycznych. Test na prawdziwych danych uruchamia się lokalnie:
  `TRILOGY_DATA=/ścieżka/do/obrazu.dmg cargo test -p trilogy-tools --test real_data`.
- Nie przepisujemy ani nie tłumaczymy do repozytorium tekstów z gry.
- Prywatny kontener z grą zostaje na komputerze właściciela: nigdy nie trafia do rejestru ani do repozytorium.
  `web/container.sh /ścieżka/do/obrazu.iso` buduje go (Podman, `ENGINE=docker` dla Dockera) i uruchamia na
  `127.0.0.1:7417` (`PORT=...` dla innego portu); strona otwiera grę od razu, bez wybierania plików
  (`http://127.0.0.1:7417/?poziom=111&komorka=39,100` od razu na poziomie i w komórce). Sam
  `web/Containerfile` buduje wersję bez gry. Portu 8080 nie zajmujemy.

## Gałęzie i pull requesty

- Każda zmiana idzie gałęzią i pull requestem do `main`. Scalamy zwykłym merge commitem (nie squash ani rebase).
- PR scala się dopiero wtedy, gdy właściciel napisze „scal”. Nigdy w turach bez jego udziału (np. `/steward`).
- Uwagi recenzentów sprawdzamy w kodzie i z zachowaniem oryginału. Jeśli gra działa tak, jak zgłoszony „błąd”,
  odrzucamy uwagę i podajemy powód.

## Budowanie

- Profil `release` ma pełne optymalizacje: całość jako jeden moduł (LTO „fat”, jedna jednostka kodu), panika kończy
  program od razu (`panic = "abort"`), bez symboli. Z niego powstają AppImage, strona i prywatny kontener, i z niego
  budujemy program, który właściciel uruchamia. Nie osłabiamy go.
- Do własnych prób (zrzuty, szybkie sprawdzenie zmiany) służy `cargo build --profile quick`: bez LTO, przebudowa po
  zmianie trwa sekundy zamiast minuty. Nic z niego nie trafia do graczy.
- Żadnych flag zależnych od procesora (`target-cpu=native` itp.) w repozytorium: AppImage i strona mają działać na
  każdym komputerze.
- Strona: `web/build.sh` usuwa z wasm tylko informacje do debugowania, a nazwy funkcji usuwa wasm-bindgen. Pełne
  `strip` zabrałoby mu sekcję `target_features`, z której odczytuje włączone funkcje WebAssembly.

## Przed pushem

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo clippy -p trilogy-viewer --lib --target wasm32-unknown-unknown -- -D warnings
cargo test --workspace
web/build.sh    # gdy zmienia się strona albo przeglądarka poziomów
```

## Przeglądy kodu

- **CodeRabbit** recenzuje każdy pull request przy otwarciu i przy każdym pushu (`.coderabbit.yaml`, recenzje po
  polsku).
- **Cotygodniowy PR zbiorczy**: workflow `weekly-review` w każdy poniedziałek otwiera PR `main → reviewed` ze
  wszystkim, co przybyło od ostatniego przeglądu. Scalaj go **zwykłym merge commitem** (nie squash ani rebase), żeby
  następny tydzień pokazywał tylko nowe zmiany.
- **Claude**: cykliczny przegląd w chmurze, w poniedziałki. Raport trafia jako komentarz do PR-a `main → reviewed`.

## Wydania

- Wersja programu jest w `Cargo.toml` (`workspace.package.version`). Wydanie to tag `vX.Y.Z` zgodny z tą wersją:
  workflow `AppImage` (`.github/workflows/release.yml`) buduje wtedy AppImage z plikiem `.zsync` i publikuje oba w
  GitHub Releases. Tag i wydanie tylko za zgodą właściciela.
- W pull requestach zmieniających `packaging/` ten sam workflow tylko buduje AppImage (artefakt do testów).
- AppImage buduje CI: lokalne pobieranie i uruchamianie `appimagetool` blokuje tryb auto Claude Code.
- AppImage z grą w środku (własny, właściciela) nigdy nie trafia na GitHub ani nigdzie indziej.

## Strona

- Wersja przeglądarkowa (`web/`) publikuje się na GitHub Pages przez workflow `pages` przy każdym pushu do `main`.
  W ustawieniach Pages źródłem musi być „GitHub Actions” (w trybie „Deploy from a branch” GitHub pokazuje tylko
  README).
- Strona ma ciemny motyw.
