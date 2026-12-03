# Publicar una versión

Las versiones se publican solas con [release-please](https://github.com/googleapis/release-please). Tú solo escribes
commits con el formato correcto y fusionas un PR.

## Flujo

1. Haces merge de PRs a `main` con títulos en [Conventional Commits](https://www.conventionalcommits.org/).
2. `release-please` abre (o actualiza) un PR llamado **`chore(main): release X.Y.Z`** con el `CHANGELOG.md` y la
   versión nueva en `Cargo.toml` y `Cargo.lock`.
3. Cuando quieras publicar, **fusionas ese PR**.
4. El workflow `release` crea el tag `vX.Y.Z` y el GitHub Release, compila en 6 plataformas y adjunta los binarios.

## Qué commits suben qué versión

| Prefijo | Efecto (antes de 1.0) | Ejemplo |
|---|---|---|
| `fix:` | sube el patch (0.1.0 → 0.1.1) | `fix: no falla con logs vacíos` |
| `feat:` | sube el patch (0.1.0 → 0.1.1) | `feat: filtro por usuario` |
| `feat!:` o `BREAKING CHANGE:` en el cuerpo | sube el minor (0.1.0 → 0.2.0) | `feat!: renombra --json` |
| `chore:`, `ci:`, `docs:`, `test:`, `refactor:` | no genera release por sí solo | |

Al llegar a 1.0 `feat` sube el minor y `!` sube el major. Para forzar una versión concreta, haz un commit vacío:

```sh
git commit --allow-empty -m "chore: release 0.2.0" -m "Release-As: 0.2.0"
```

## Binarios publicados

| Plataforma | Archivo |
|---|---|
| Linux x86_64 | `slowlog-vX.Y.Z-x86_64-unknown-linux-gnu.tar.gz` |
| Linux ARM64 | `slowlog-vX.Y.Z-aarch64-unknown-linux-gnu.tar.gz` |
| macOS Intel | `slowlog-vX.Y.Z-x86_64-apple-darwin.tar.gz` |
| macOS Apple Silicon | `slowlog-vX.Y.Z-aarch64-apple-darwin.tar.gz` |
| Windows x86_64 | `slowlog-vX.Y.Z-x86_64-pc-windows-msvc.zip` |
| Windows ARM64 | `slowlog-vX.Y.Z-aarch64-pc-windows-msvc.zip` |

Cada archivo trae su `.sha256`, y el release incluye también `SHA256SUMS`. Dentro del archivo van el binario,
`LICENSE` y los README.

Verificar y usar (Linux/macOS):

```sh
shasum -a 256 -c slowlog-vX.Y.Z-aarch64-apple-darwin.tar.gz.sha256
tar -xzf slowlog-vX.Y.Z-aarch64-apple-darwin.tar.gz
./slowlog-vX.Y.Z-aarch64-apple-darwin/slowlog --help
```

En Windows: descomprime el `.zip` y ejecuta `slowlog.exe` desde Windows Terminal.

> **macOS:** los binarios no están firmados ni notarizados. Si Gatekeeper lo bloquea:
> `xattr -d com.apple.quarantine ./slowlog`. **Windows:** SmartScreen puede avisar por lo mismo.

## Configuración inicial (una sola vez)

1. **Settings → Actions → General → Workflow permissions:** marca *Read and write permissions* y activa
   *Allow GitHub Actions to create and approve pull requests*. Sin esto release-please no puede abrir su PR.
2. Si usas rulesets o branch protection en `main`, el PR de release pasa por las mismas reglas que cualquier otro.
3. Los PRs creados con el `GITHUB_TOKEN` por defecto **no disparan la CI** (límite de GitHub). Si quieres que el PR de
   release ejecute `ci`, crea un PAT (o GitHub App) con permisos de contenido y PRs, guárdalo como secret
   `RELEASE_PLEASE_TOKEN` y añade `token: ${{ secrets.RELEASE_PLEASE_TOKEN }}` en el paso `release-please` de
   `.github/workflows/release.yml`. Alternativa sin secrets: cierra y reabre el PR para lanzar la CI.

## Reintentar una release que falló a mitad

Si el tag y el Release ya existen pero falló algún build o la subida:

1. **Actions → release → Run workflow**, con `tag` = `vX.Y.Z`.
2. Recompila y vuelve a adjuntar los archivos (`--clobber` sobrescribe los existentes).

## Archivos involucrados

| Archivo | Para qué |
|---|---|
| `.github/workflows/release.yml` | release-please + compilación + subida de binarios |
| `release-please-config.json` | configuración (qué archivos de versión toca) |
| `.release-please-manifest.json` | versión actual; lo actualiza release-please, no lo edites a mano |
| `CHANGELOG.md` | lo genera release-please |

Las actions están fijadas por SHA, como en el resto de workflows (la CI lo comprueba); Dependabot las actualiza.
