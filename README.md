# ⚡ Optimax — Control de Rendimiento y Desinstalador Limpio para Windows

**Optimax** es una utilidad de escritorio ligera desarrollada en **Rust** (`eframe/egui` + Windows API) diseñada para optimizar el consumo de memoria RAM, suspender procesos en segundo plano y desinstalar aplicaciones eliminando sus rastros residuales.

---

## ✨ Características principales

- **📊 Monitor de RAM en tiempo real:** Visualiza el uso de memoria y libera memoria inactiva (`EmptyWorkingSet`) con un clic o de forma automática cada 20 segundos.
- **❄ Congelamiento de procesos:** Suspende (`NtSuspendProcess`) y reanuda aplicaciones pesadas sin cerrarlas para ahorrar CPU y RAM.
- **🗑 Desinstalador inteligente y limpio:**
  - Detecta si la aplicación está abierta antes de desinstalarla y ofrece cerrarla automáticamente.
  - Ejecuta la desinstalación y limpia carpetas residuales en `Program Files`, `AppData`, `ProgramData` y entradas huérfanas en el Registro de Windows.
- **🖥 Servicio ligero en bandeja del sistema:** Se ejecuta en segundo plano con acceso rápido desde el ícono del área de notificaciones.

---

## 💻 Requisitos del sistema

- **Sistema operativo:** Windows 10 o Windows 11 (64 bits).
- **Permisos:** Privilegios de Administrador (necesarios para gestionar procesos del sistema y desinstalar programas).
- **Dependencias adicionales:** Ninguna si descargas el ejecutable compilado (`.exe`).

---

## 📥 Descarga e instalación rápida (Para usuarios)

No necesitas instalar Rust ni herramientas de desarrollo:

1. Ve a la sección **[Releases](https://github.com/CristianBelalcazar/Optimax/releases)** en la parte derecha de este repositorio.
2. Descarga el archivo **`optimax.exe`** de la última versión publicada.
3. Haz clic derecho sobre `optimax.exe` y selecciona **Ejecutar como administrador** (o haz doble clic y acepta el aviso de Control de Cuentas de Usuario).
4. Optimax se instalará automáticamente en `C:\Program Files\Optimax`, creará su acceso directo en el Escritorio y quedará activo en la bandeja del sistema.

> **Nota:** Al ser un ejecutable independiente sin firma comercial de Microsoft, Windows Defender SmartScreen puede mostrar un aviso preventivo la primera vez. Haz clic en **"Más información" → "Ejecutar de todas formas"**.

---

## 🛠 Compilar desde el código fuente (Para desarrolladores)

### Requisitos previos
- [Rust y Cargo](https://rustup.rs/) (`stable-x86_64-pc-windows-msvc`)
- Herramientas de compilación de C++ de Visual Studio (Build Tools)

### Pasos

```bash
git clone https://github.com/CristianBelalcazar/Optimax.git
cd Optimax
cargo build --release
```

El ejecutable compilado quedará en `target\release\optimax.exe`.

---

## 👤 Autor

Desarrollado por **Cristian Belalcazar**
- **GitHub:** [@CristianBelalcazar](https://github.com/CristianBelalcazar)
- **Portafolio:** [cristian-dev-portafolio.vercel.app](https://cristian-dev-portafolio.vercel.app/)
