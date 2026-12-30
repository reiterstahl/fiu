<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="arte/fiu-animado-fondo-oscuro.svg">
  <img src="arte/fiu-animado.svg" width="288" alt="Fiu">
</picture>

**Arrastrá. Fiu. Ya está allá, y está entero.**

Un copiador de archivos sencillo para Windows, con una sola obsesión: que tus archivos lleguen *enteros*.

Hermano de **[Zas](https://github.com/reiterstahl/zas)**, el visor de imágenes, y de **[Pidi](https://github.com/reiterstahl/pidi)**, el lector de PDF.

[English](README.md) · **Español**

</div>

**[Descargar para Windows](https://github.com/reiterstahl/fiu/releases/latest)** · 64 bits, sin permisos de administrador

> El instalador no tiene firma digital, así que SmartScreen puede mostrar una advertencia. Se compila en GitHub, desde este código.

## La meta

**Hacer el copiador de archivos más confiable del mundo.**

Es una meta, no una afirmación. Solo lo diremos cuando lo demuestren pruebas que cualquiera pueda repetir: discos desconectados, discos llenos, apagones y archivos alterados.

La velocidad viene después, y se mide con honestidad: desde que das la orden hasta que podés usar tus archivos, ya comprobados.

## La consigna

**Si pone en riesgo un archivo, queda afuera.**

- Copiar, comprobar, retomar, mover. Nada más.
- Sin cuentas, sin nube, sin anuncios.
- Ante la duda, Fiu conserva las dos copias y te avisa.
- Nada se llama «verificado» si no se volvió a leer y se comparó.

## Lo que tiene que garantizar

Estas son las promesas que guían el diseño. Cada una se marca cuando una prueba la demuestra.

- [x] **Nunca medio archivo.** Con la comprobación encendida, como viene, un archivo recibe su nombre final solo cuando está completo y comparado. Mientras tanto lleva uno temporal.
- [x] **Nunca sobrescribe por su cuenta.** Si ya existe algo con ese nombre, queda como estaba y Fiu te lo dice, aunque haya aparecido durante la copia.
- [x] **El original no se toca** mientras se copia.
- [x] **Comprobado con BLAKE3.** La copia se vuelve a leer del disco y se compara con el original.
- [x] **Retoma donde quedó** tras un apagón o un disco desconectado, sin repetir lo ya confirmado.
- [x] **Conoce tus discos.** Si Windows le da la misma letra a otro disco, Fiu espera al correcto.
- [x] **Al mover, borrar es lo último.** El original se va solo cuando todo llegó, está comprobado y bien guardado.
- [x] **No se pega con un disco que falla.** Lo que no se puede leer se salta y se informa, y el resto sigue.
- [x] **Errores claros.** Qué archivo, en qué momento y por qué.

## Estado

**Tiene una ventana chica.** Arrastrás archivos o carpetas, elegís dónde dejarlos y mirás la velocidad dibujada en el fondo. Podés pausar, posponer y decidir qué hacer con lo que ya existe. Con doble clic ves los archivos: los que están en curso, los que fallaron, para reintentarlos, y la lista completa, para buscar y quitar lo que no querías copiar, aunque vaya por la mitad. Quitar algo nunca borra el original. Una copia a un disco ocupado espera en una cola a la vista, y una a otro disco empieza de una vez. Cuando todo sale bien se cierra sola, y eso también se puede apagar. Los colores se eligen, con un tema de negro sólido para pantallas OLED.

También mueve. En el mismo disco es inmediato. Entre dos discos copia todo, lo comprueba y recién al final borra los originales. Si algo no llegó bien, no borra ninguno.

También puede copiar y mover entre discos por el Explorador: copiás o cortás y pegás, o arrastrás, como siempre, y lo hace Fiu. Se elige al instalarlo y se cambia en su menú. Mover dentro del mismo disco, duplicar en la misma carpeta y lo que pide permisos de administrador siguen siendo de Windows.

Se probó en computadoras de verdad, con discos internos y un SSD por USB, y en máquinas virtuales con miles de interrupciones al azar. Falta probarlo con una carpeta compartida en otra computadora.

Además funciona desde la línea de comandos:

```powershell
fiu copy D:\Videos\viaje.mov E:\Respaldo\viaje.mov
fiu copy D:\Fotos E:\Fotos --jobs 4
fiu move D:\Videos\2025 E:\Videos\2025
```

Antes de darle a una copia su nombre final, Fiu la manda al disco, la vuelve a leer desde ahí y la compara con el original. Eso lleva tiempo, sobre todo con miles de archivos chicos. `--verify none` se lo salta.

Si la copia se corta, `fiu resume` la continúa, aunque el disco vuelva con otra letra. También podés posponerla vos: Fiu suelta los discos y la deja en pendientes. Los archivos de 16 MB o más siguen desde donde iban, y lo que ya había se vuelve a comparar con el original.

## Tecnología

| Tecnología | Qué hace acá |
|---|---|
| [Rust](https://www.rust-lang.org) | Todo el programa, compilado a código nativo, sin runtime ni framework de interfaz |
| `CopyFile2` de Win32 | El primer motor de copia, con progreso y cancelación |
| Win32 y GDI | La ventana, dibujada por Fiu |
| [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | Comprobar que la copia es igual al original |

## Estructura

| Carpeta | Contenido |
|---|---|
| `crates/core` | El motor de copia |
| `crates/fiu` | La línea de comandos |
| `crates/window` | La ventana |
| `crates/shell` | La extensión que le pasa a Fiu lo que se copia y se mueve en el Explorador |
| `crates/lab` | El banco de pruebas: fallas a pedido y discos virtuales. Nunca se distribuye |
| `installer` | El instalador |
| `arte` | Logo, animación e icono |
| `tools` | Guiones de revisión |
| `docs` | El [plan](docs/plan.md) y el [encargo original](docs/prompt-semilla.md) |

El código y sus comentarios están en inglés.

## Compilar

Para revisar el código solo hacen falta Linux y Docker:

```bash
tools/check.sh   # formato, revisión para Windows y las pruebas que no lo necesitan
```

El instalador, con lo que haya compilado:

```bash
tools/installer.sh carpeta-con-los-programas
```

Las pruebas que valen corren en Windows real. Estas crean discos virtuales, los llenan, los desconectan y los borran. Necesitan una consola abierta como administrador:

```powershell
$env:FIU_LAB = 1
cargo test -p fiu-lab -- --ignored --test-threads=1
```

## Hoja de ruta

- [x] Cimientos y banco de pruebas en un Windows real
- [x] Copia local segura, desde la línea de comandos
- [x] Comprobación que lee del disco y no de la memoria
- [x] Retomar después de una interrupción
- [x] Discos USB, y comparación con otros copiadores
- [ ] Una carpeta compartida en otra computadora
- [x] La ventana: arrastrar, mirar, pausar
- [x] Mover
- [x] Integración con el Explorador
- [x] Primera versión pública

## Licencia

Fiu es software libre bajo la [GPL-3.0](LICENSE): podés usarlo, estudiarlo, compartirlo y modificarlo. Si distribuís tu propia versión, tenés que compartir su código con la misma licencia.
