<div align="center">

# Vasak File Manager

[![Quality Gate Status](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=alert_status)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)
[![Lines of Code](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=ncloc)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)
[![Bugs](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=bugs)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)
[![Maintainability Rating](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=sqale_rating)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)
[![Security Rating](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=security_rating)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)
[![Reliability Rating](https://sonarcloud.io/api/project_badges/measure?project=Vasak-OS_vasak-file-manager&metric=reliability_rating)](https://sonarcloud.io/summary/new_code?id=Vasak-OS_vasak-file-manager)

Gestor de archivos de escritorio para VasakOS.

![VasakOS](https://img.shields.io/badge/VasakOS-Desktop-6A0DAD?style=flat-square)
![Platform](https://img.shields.io/badge/platform-Linux-1793D1?style=flat-square&logo=linux&logoColor=white)
![License](https://img.shields.io/badge/license-GPL--3.0-4CAF50?style=flat-square)
![Release](https://img.shields.io/github/v/release/Vasak-OS/vasak-file-manager?style=flat-square&color=4CAF50)

</div>

## Resumen

Vasak File Manager es una aplicación de escritorio hecha con Tauri 2 y Vue 3 para explorar y administrar archivos en VasakOS.

Lo que hace hoy, según el código:

- Navega carpetas con pestañas, barra de ruta, historial atrás/adelante, ir al directorio superior e inicio.
- Permite vista de lista o cuadrícula, orden por nombre/elementos/tamaño/modificado, escala de íconos y columnas configurables en la vista de lista.
- Soporta vista dividida en dos paneles (horizontal o, en ventanas angostas, apilada), con tamaño ajustable.
- Muestra una barra lateral con rutas del sistema, unidades/discos detectados y discos en la nube de las cuentas en línea (`vasak-accounts`/GVFS). Permite montar y desmontar unidades, montar recursos de red y cambiar la etiqueta de un volumen.
- Crea archivos y carpetas, también desde plantillas de `~/Templates`, y renombra uno o varios elementos (renombrado por lote).
- Copia, mueve, elimina (a papelera o definitivo según el caso), crea enlaces y deshace/rehace operaciones. Muestra conflictos y progreso de operaciones.
- Comprime y descomprime archivos (`zip`, `tar`, `tar.gz`, `tar.xz`, `tar.bz2`, `tar.zst`, `7z`; extracción según las herramientas disponibles, incluido `rar` si está instalado `unrar`).
- Ofrece búsqueda rápida en la carpeta actual y búsqueda global (consulta el índice que mantiene `vasak-prism`).
- Abre archivos con la aplicación predeterminada o con «Abrir con», y puede abrir una terminal en la ruta actual.
- Muestra vista previa/información del elemento y una vista rápida (Quick View) para imágenes, video, audio, PDF y texto.
- Genera miniaturas para imágenes, videos, PDF y fuentes; calcula tamaños de carpetas y cantidad de elementos de forma diferida.
- Soporta arrastrar y soltar interno y externo (plugin de Wayland), menú contextual del escritorio, atajos de teclado y papelera.
- Expone `org.freedesktop.FileManager1` en D-Bus (`ShowFolders`, `ShowItems`, `ShowItemProperties`) y usa instancia única para abrir rutas en la ventana existente.
- Carga traducciones desde `src-tauri/locales` (español e inglés) y toma el idioma inicial de `LC_ALL`/`LC_MESSAGES`/`LANG` (si no hay uno válido, usa español).

## Instalación

### Desde el PKGBUILD (Arch Linux)

La receta está en `Vasak-OS/PKGBUILDS` (`vasak-file-manager-git/PKGBUILD`):

```bash
git clone https://github.com/Vasak-OS/PKGBUILDS.git
cd PKGBUILDS/vasak-file-manager-git
makepkg -si
```

Dependencias declaradas en la receta (resumen): GTK/WebKit (`gtk3`, `webkit2gtk-4.1`, `cairo`, `gdk-pixbuf2`, `glib2`, `libsoup3`), integración de escritorio (`dbus`, `desktop-file-utils`, `hicolor-icon-theme`, `shared-mime-info`, `xdg-utils`), cuentas y montaje (`vasak-accounts`, `gvfs-dnssd`, `udisks2`), multimedia/miniaturas (`gst-plugins-base/good/bad`, `gst-libav`) y herramientas de archivo (`7zip`, `zip`, `unzip`, `tar`, `cpio`, `libarchive`, `zstd`).

Opcionales (`optdepends`): `polkit-vasak-agent`, `unrar`, `ffmpeg`, `poppler`, `sshfs`, `fuse3`.

## Desarrollo

### Requisitos

- [Rust](https://rustup.rs/) (stable)
- [Bun](https://bun.sh/)
- Dependencias del sistema para compilar Tauri/WebKitGTK en Linux (como en CI): `libwebkit2gtk-4.1-dev`, `lld`, `build-essential`.

Para ejecutar todas las pruebas de Rust también se usan herramientas que el código invoca (`libarchive-tools`/`bsdtar`, `zip`, `unzip`, `p7zip-full`, `zstd`, `cpio`, `poppler-utils`).

### Comandos

```bash
# Instalar dependencias JS
bun install --frozen-lockfile

# Desarrollo (frontend + Tauri)
bun run dev

# Compilar frontend (vue-tsc + vite)
bun run build

# Vista previa del frontend
bun run preview

# Pruebas JS
bun test

# Lint (Biome)
bun run lint
bun run lint:fix
bun run format

# Tauri CLI
bun run tauri -- <comando>
```

## Estructura

```text
vasak-file-manager/
├── src/                        # Frontend Vue 3
│   ├── assets/                 # Estilos globales
│   ├── components/             # UI del navegador, diálogos, sidebar, pestañas
│   ├── composables/            # Lógica del navegador (selección, drag, teclado, menús)
│   ├── constants/              # Constantes (extensiones, etc.)
│   ├── layouts/                # Layout de ventana
│   ├── stores/                 # Estado (Pinia): workspaces, ajustes, búsqueda, etc.
│   ├── tools/                  # Utilidades
│   ├── types/                  # Tipos
│   ├── utils/                  # Utilidades (rutas, archivos, fechas)
│   └── views/                  # Vistas (navegador, búsqueda global, papelera, ajustes)
├── src-tauri/                  # Backend Tauri (crate `vasak-file-manager`)
│   ├── src/
│   │   ├── commands/           # Comandos Tauri (operaciones, webkit, volumen, launcher)
│   │   ├── global_search/      # Lectura del índice de búsqueda global
│   │   ├── open_with/          # Aplicaciones asociadas / abrir con
│   │   ├── terminal/           # Apertura de terminal
│   │   ├── compress.rs         # Compresión de archivos
│   │   ├── extract.rs          # Extracción de archivos
│   │   ├── dir_reader.rs       # Lectura de directorios y unidades
│   │   ├── file_manager1.rs    # Interfaz D-Bus org.freedesktop.FileManager1
│   │   ├── file_operations.rs  # Copiar/mover/borrar/enlaces
│   │   ├── mount_watcher.rs    # Aviso de cambios de montajes
│   │   ├── undo.rs             # Historial de deshacer/rehacer y papelera
│   │   └── lib.rs              # Arranque y registro de plugins/comandos
│   ├── locales/                # Traducciones (en.yml, es.yml)
│   ├── icons/                  # Íconos de la app
│   ├── capabilities/           # Capacidades Tauri
│   └── tauri.conf.json         # Configuración de Tauri/bundle
├── tests/                      # Pruebas JS (bun test)
└── .github/workflows/ci.yml    # CI compartido de VasakOS
```

## Pruebas y calidad

```bash
# Pruebas JS (como en CI)
bun test

# Lint
bunx --bun biome check .

# Tipos
bunx vue-tsc --noEmit

# Pruebas Rust (las que corre el CI)
cd src-tauri && cargo fmt --check
cd src-tauri && cargo test -p vasak-file-manager --locked
```

El CI (`.github/workflows/ci.yml`) usa el workflow compartido `Vasak-OS/.github/.github/workflows/app.yml` con `pruebas_rust: -p vasak-file-manager` y `bibliotecas_cortan: true`.

## Configuración

La aplicación no define un archivo de configuración propio con claves documentadas aquí. Usa `tauri-plugin-config-manager` para leer/aplicar la configuración del sistema (por ejemplo el tema) y `tauri-plugin-store` para estado de la aplicación (disposición, espacios de trabajo, ajustes). El idioma se toma del entorno (`LC_ALL`, `LC_MESSAGES`, `LANG`; si no hay uno válido, usa español).

## Contribuir

- [Guía de contribución](https://github.com/Vasak-OS/.github/blob/main/CONTRIBUTING.md)
- [Plantillas de issues](https://github.com/Vasak-OS/.github/tree/main/.github/ISSUE_TEMPLATE)
- [Seguridad](https://github.com/Vasak-OS/.github/blob/main/SECURITY.md)
- [Avisos](https://github.com/Vasak-OS/.github/blob/main/AVISOS.md)
- Reglas del taller: [AGENTS.md](https://github.com/Vasak-OS/workspace/blob/main/AGENTS.md)

## Contribuidores

> Este bloque lo actualiza el CI; muestra quienes aportaron código a este repo.

<div align="center">
  <a href="https://github.com/JoaquinDecima" target="_blank"><img src="https://avatars.githubusercontent.com/u/11674229?v=4&s=40" width="40" height="40" alt="JoaquinDecima" style="border-radius: 50%; margin: 2px;" title="JoaquinDecima (628 contribuciones)"></a><a href="https://github.com/dependabot[bot]" target="_blank"><img src="https://avatars.githubusercontent.com/in/29110?v=4&s=40" width="40" height="40" alt="dependabot[bot]" style="border-radius: 50%; margin: 2px;" title="dependabot[bot] (5 contribuciones)"></a><a href="https://github.com/ManuLosta" target="_blank"><img src="https://avatars.githubusercontent.com/u/66080281?v=4&s=40" width="40" height="40" alt="ManuLosta" style="border-radius: 50%; margin: 2px;" title="ManuLosta (1 contribuciones)"></a><a href="https://github.com/dubermar" target="_blank"><img src="https://avatars.githubusercontent.com/u/167681084?v=4&s=40" width="40" height="40" alt="dubermar" style="border-radius: 50%; margin: 2px;" title="dubermar (1 contribuciones)"></a>
</div>

[Ver todos los contribuidores](https://github.com/Vasak-OS/vasak-file-manager/graphs/contributors)

## Donadores

<div align="center">
  <a href="https://github.com/sponsors/JoaquinDecima/sponsorships?tier_id=402280&preview=false" target="_blank">
    <img src="https://img.shields.io/badge/Sponsor-$1-ff69b4?style=for-the-badge&logo=github-sponsors&logoColor=white" alt="Sponsor $1" />
  </a>
  <a href="https://github.com/sponsors/JoaquinDecima/sponsorships?tier_id=402281&preview=false" target="_blank">
    <img src="https://img.shields.io/badge/Sponsor-$2-blue?style=for-the-badge&logo=github-sponsors&logoColor=white" alt="Sponsor $2" />
  </a>
  <a href="https://github.com/sponsors/JoaquinDecima/sponsorships?tier_id=402282&preview=false" target="_blank">
    <img src="https://img.shields.io/badge/Sponsor-$5-green?style=for-the-badge&logo=github-sponsors&logoColor=white" alt="Sponsor $5" />
  </a>
  <a href="https://github.com/sponsors/JoaquinDecima/sponsorships?tier_id=402283&preview=false" target="_blank">
    <img src="https://img.shields.io/badge/Sponsor-$10-orange?style=for-the-badge&logo=github-sponsors&logoColor=white" alt="Sponsor $10" />
  </a>
</div>

---

<div align="center">

Hecho con 💜 para VasakOS

</div>
