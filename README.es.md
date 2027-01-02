<div align="center">

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="arte/fiu-animado-fondo-oscuro.svg">
  <img src="arte/fiu-animado.svg" width="288" alt="Fiu">
</picture>

**Arrastrá. Fiu. Ya está allá, y está entero.**

Un copiador de archivos sencillo para Windows, con una sola obsesión: que tus archivos lleguen *enteros*.

[![Rust](https://img.shields.io/badge/Rust-2024-FF4F2E?style=flat-square&labelColor=343840&logo=rust&logoColor=white)](https://www.rust-lang.org)
[![Windows 10 o posterior](https://img.shields.io/badge/Windows-10%20%7C%2011-FF4F2E?style=flat-square&labelColor=343840)](https://github.com/reiterstahl/fiu/releases/latest)
[![BLAKE3](https://img.shields.io/badge/Comprobado%20con-BLAKE3-FF4F2E?style=flat-square&labelColor=343840)](https://github.com/BLAKE3-team/BLAKE3)
[![Última versión](https://img.shields.io/github/v/release/reiterstahl/fiu?style=flat-square&label=Versi%C3%B3n&color=FF4F2E&labelColor=343840)](https://github.com/reiterstahl/fiu/releases/latest)
[![Licencia GPL-3.0](https://img.shields.io/badge/Licencia-GPL--3.0-FF4F2E?style=flat-square&labelColor=343840)](LICENSE)

Hermano de **[Zas](https://github.com/reiterstahl/zas)**, el visor de imágenes, de **[Pidi](https://github.com/reiterstahl/pidi)**, el lector de PDF, y de **[Mausi](https://github.com/reiterstahl/mausi)**, que mantiene el cursor a la misma altura entre monitores.

**[⬇ Descargar Fiu 1.1.3 para Windows (.exe)](https://github.com/reiterstahl/fiu/releases/download/v1.1.3/Instalar-Fiu-1.1.3.exe)**

**[fiu.centeran.com](https://fiu.centeran.com/es/)** · [Todas las versiones](https://github.com/reiterstahl/fiu/releases)

[English](README.md) · **Español**

</div>

![Fiu copia tres videos y después los vuelve a leer para comprobarlos, en verde](docs/img/window-es.png)

## Página web

**[fiu.centeran.com](https://fiu.centeran.com/es/)** muestra lo que hace Fiu a medida que bajás. Está en español y en inglés.

[![Página de Fiu: fiu.centeran.com](docs/img/site-es.jpg)](https://fiu.centeran.com/es/)

## La meta

**Hacer el copiador de archivos más confiable del mundo.**

Es una meta, no una afirmación. Solo lo diremos cuando lo demuestren pruebas que cualquiera pueda repetir: discos desconectados, discos llenos, apagones y archivos alterados. Más abajo está [lo que ya se probó](#cómo-lo-probamos) y [lo que todavía falta](#límites-conocidos).

La velocidad viene después, y se mide con honestidad: desde que das la orden hasta que podés usar tus archivos, ya comprobados.

## La consigna

**Si pone en riesgo un archivo, queda afuera.**

- Copiar, comprobar, retomar, mover. Nada más.
- Sin cuentas, sin nube, sin anuncios.
- Ante la duda, Fiu conserva las dos copias y te avisa.
- Nada se llama «verificado» si no se volvió a leer y se comparó.

## Lo que garantiza

Estas son las promesas que guían el diseño. Cada una se marcó cuando una prueba la demostró.

- [x] **Nunca medio archivo.** Con la comprobación encendida, como viene, un archivo recibe su nombre final solo cuando está completo y comparado. Mientras tanto lleva uno temporal.
- [x] **Nunca sobrescribe por su cuenta.** Si ya existe algo con ese nombre, queda como estaba hasta que vos decidas, aunque haya aparecido durante la copia.
- [x] **El original no se toca** mientras se copia.
- [x] **Comprobado contra el original.** La copia se vuelve a leer del disco, no de la memoria, y se compara.
- [x] **Retoma donde quedó** tras un apagón o un disco desconectado.
- [x] **Conoce tus discos.** Si Windows le da la misma letra a otro disco, Fiu espera al correcto.
- [x] **Al mover, borrar es lo último.** Los originales se van solo cuando todo llegó, está comprobado y bien guardado.
- [x] **No se pega con un disco que falla.** Lo que no se puede leer se salta y se informa, y el resto sigue.
- [x] **Errores claros.** Qué archivo, en qué momento y por qué.

## Funciones

### Copiar

- **Cada archivo se comprueba**, y lo que ya está comprobado se pone verde. La comprobación se puede apagar en el menú.
- **Arrastrá, pegá o elegí:** soltá archivos en la ventana, pegalos con <kbd>Ctrl</kbd>+<kbd>V</kbd>, elegilos desde el menú o usá **Enviar a** en el Explorador.
- **La velocidad, dibujada en el fondo**, con lo que falta y cuánto debería tardar.
- **También viajan las fechas, los atributos y los datos adicionales.** NTFS permite que un archivo lleve datos extra que no se ven. Fiu los copia y los compara, y te avisa cuando el disco de destino no los puede guardar.
- **No deja que la computadora se suspenda** mientras copia. La pantalla sí se puede apagar.
- **Se cierra sola** dos segundos después de terminar, si todo salió bien. Eso se puede apagar. Si algo falló, queda abierta y te lo dice.

### Cuando algo ya existe

Fiu muestra los dos archivos lado a lado, con su imagen, su fecha y su tamaño, y dice cuál es más reciente y cuál es más grande. Podés omitirlo, reemplazarlo o conservar los dos, y usar la misma respuesta para los que siguen. Los demás archivos se siguen copiando mientras decidís.

![Fiu compara dos versiones de la misma foto y ofrece omitir, reemplazar o conservar las dos](docs/img/exists-es.png)

- **Reemplaza con cuidado:** el archivo que estaba se va solo cuando el nuevo ya llegó y está comprobado.
- **Al conservar los dos**, el nuevo se guarda como `foto (2).jpg`, `foto-001.jpg` o `foto_001.jpg`, como prefieras.

### La lista de archivos

Con doble clic en la ventana, o con **Archivos**, ves lo que se está copiando, lo que falló y la lista completa. Podés buscar, abrir las carpetas y quitar lo que no querías copiar, aunque vaya por la mitad, o devolverlo. Quitar algo nunca borra el original.

![La lista de archivos de una copia, con un buscador y el avance de cada archivo](docs/img/files-es.png)

### Varias copias

Una copia a un disco ocupado espera en una cola a la vista. Una a otro disco empieza de una vez. Cada copia tiene sus propios botones en la misma ventana, y **Empezar ya** se salta la cola.

![Dos copias a la vez y una tercera en cola](docs/img/queue-es.png)

### Pausar, posponer y retomar

- **Pausar** detiene la copia un momento.
- **Posponer** suelta los discos, para que los desconectes o apagues la computadora, y deja la copia en pendientes.
- **Si se va la luz o se desconecta un disco,** Fiu ofrece seguir desde donde iba. Si volvés a conectar el disco con la ventana abierta, sigue solo, aunque cambie de letra.
- **Los archivos grandes siguen desde la mitad.** A partir de 16 MB no empiezan de nuevo, y lo que ya había se vuelve a comparar con el original.

### Mover

- **En el mismo disco** es inmediato: solo cambian los nombres.
- **Entre dos discos** Fiu siempre comprueba la copia antes de borrar. Si falla la copia o queda un conflicto sin resolver, no empieza a borrar. Los enlaces y los archivos que omitiste se quedan. Al borrar, Fiu vuelve a comparar cada par. Si un archivo cambió o el destino no admite sus datos adicionales, conserva ese original. Para entonces puede haber borrado otros.

### El Explorador

Si querés, Fiu hace las copias del Explorador: copiás o cortás y pegás, o arrastrás, como siempre. Se elige al instalarlo y se cambia en el menú. Si la copia es muy corta, la ventana ni aparece.

Algunas cosas siguen siendo de Windows: mover dentro del mismo disco, duplicar en la misma carpeta, las carpetas que piden permisos de administrador y lo que no está en una carpeta de un disco, como un teléfono o lo que hay dentro de un ZIP. Si por algún motivo Fiu no se puede abrir, la copia la hace Windows.

### Discos que fallan

Un disco dañado puede dejar a un programa esperando para siempre. Fiu se salta lo que no puede leer, te dice qué archivos fueron y sigue. **Detener** responde en pocos segundos aunque el disco no conteste. Después podés reintentar uno o todos, o copiar la lista de problemas.

### Archivos en la nube

Fiu reconoce los archivos que OneDrive tiene solo en la nube, dice cuánto falta descargar, muestra el avance y se puede detener en cualquier momento.

### Tus colores

Claro, oscuro, negro sólido para pantallas OLED, o igual que Windows. Hay ocho colores de acento y un borde fino opcional.

## Instalar

Necesita Windows 10 o posterior, de 64 bits.

1. Descargá [`Instalar-Fiu-1.1.3.exe`](https://github.com/reiterstahl/fiu/releases/download/v1.1.3/Instalar-Fiu-1.1.3.exe) y abrilo. Se instala solo para tu usuario y no pide permisos de administrador.
2. En la última página, elegí si querés que Fiu haga las copias del Explorador. La casilla viene desmarcada en una instalación nueva. Al actualizar, conserva tu elección.

Para actualizar, instalá la versión nueva sobre la anterior. No hace falta reiniciar.

El instalador no tiene firma digital, así que SmartScreen puede mostrar una advertencia. Se compila en GitHub, desde este código, y podés compararlo con el archivo `SHA256SUMS.txt` de cada [versión](https://github.com/reiterstahl/fiu/releases):

```powershell
Get-FileHash .\Instalar-Fiu-1.1.3.exe
```

Las versiones posteriores a la 1.0.0 traen además un registro firmado del código y la corrida de donde salieron. Se comprueba con [GitHub CLI](https://cli.github.com), como en este ejemplo para la 1.1.3.

```powershell
gh attestation verify .\Instalar-Fiu-1.1.3.exe --repo reiterstahl/fiu --source-ref refs/tags/v1.1.3
```

`Instalar-Fiu-1.1.3.exe /S` lo instala en silencio. Así no toma las copias del Explorador: a eso solo le puede decir que sí una persona.

Fiu sigue el idioma de tu Windows: español, o inglés para cualquier otro.

Si algo no funciona como debería, contanos en [Issues](https://github.com/reiterstahl/fiu/issues).

## Privacidad

Fiu no recoge ni envía ningún dato, y no tiene código para conectarse a Internet. Tampoco busca actualizaciones. Cuando copiás un archivo que está solo en la nube, quienes lo descargan son Windows y OneDrive.

Guarda dos cosas, las dos en tu computadora:

| Qué | Dónde | Cuándo se va |
|---|---|---|
| Tus opciones | `HKCU\Software\Fiu`, en el registro | Al desinstalar Fiu |
| Las copias sin terminar, con las rutas de sus archivos | `%LOCALAPPDATA%\Fiu` | Cada una, cuando termina o la quitás de pendientes |

## Controles

| Acción | Teclado | Ratón |
|---|---|---|
| Copiar algo | <kbd>Ctrl</kbd>+<kbd>V</kbd> con archivos copiados en el Explorador | Soltarlo en la ventana |
| Mover algo | <kbd>Ctrl</kbd>+<kbd>V</kbd> con archivos cortados en el Explorador | Soltarlo con <kbd>Shift</kbd> apretada |
| Pausar o seguir todas las copias | <kbd>Espacio</kbd> | Botón **Pausar** |
| Recorrer los botones | <kbd>Tab</kbd> / <kbd>Shift</kbd>+<kbd>Tab</kbd>, y <kbd>Enter</kbd> para apretar uno | |
| Salir de una pregunta | <kbd>Esc</kbd> | |
| Ver los archivos | | Doble clic, o **Archivos** |
| Opciones | | Clic derecho, o **…** |

Con la lista de archivos abierta:

| Acción | Teclado |
|---|---|
| Buscar | <kbd>Ctrl</kbd>+<kbd>F</kbd> |
| Recorrer la lista | <kbd>↑</kbd> <kbd>↓</kbd>, <kbd>Re Pág</kbd> <kbd>Av Pág</kbd>, <kbd>Inicio</kbd> <kbd>Fin</kbd> |
| Abrir o cerrar una carpeta | <kbd>→</kbd> / <kbd>←</kbd> |
| Elegir varios | <kbd>Shift</kbd> con las flechas o un clic, <kbd>Ctrl</kbd> con un clic |
| Elegir todos | <kbd>Ctrl</kbd>+<kbd>A</kbd> |
| Quitar de la copia | <kbd>Supr</kbd> |

## Opciones

Con clic derecho en la ventana, o con **…**. Quedan guardadas.

| Opción | Valores | De fábrica |
|---|---|---|
| Comprobar las copias | Sí, no | Sí |
| Cerrar al terminar, si todo salió bien | Sí, no | Sí |
| Copiar y mover con Fiu en el Explorador | Sí, no | Lo que elegiste al instalar |
| Al conservar los dos | `(2)`, `-001`, `_001` | `(2)` |
| Tema | Como Windows, claro, oscuro, OLED | Como Windows |
| Color | Brasa, Mandarina, Relámpago, Menta, Cielo, Uva, Chicle, Escarcha | Brasa |
| Borde | Fino, sin borde | Fino |

## Línea de comandos

El instalador también deja `fiu.exe` en `%LOCALAPPDATA%\Programs\Fiu`. Usa el mismo motor que la ventana.

```powershell
fiu copy D:\Videos\viaje.mov E:\Respaldo\viaje.mov
fiu copy D:\Fotos E:\Fotos --jobs 4
fiu move D:\Videos\2025 E:\Videos\2025
fiu resume
```

| Comando | Qué hace |
|---|---|
| `fiu copy <origen> <destino>` | Copia un archivo o una carpeta. El destino es la ruta final exacta |
| `fiu move <origen> <destino>` | Lo mismo, y al final borra los originales |
| `fiu resume [<id>]` | Sigue con una copia sin terminar, o las lista si hay varias |
| `fiu forget <id>` | Quita una de esa lista. Lo que había copiado queda |

| Opción | Qué hace |
|---|---|
| `--jobs 1-32` | Cuántos archivos a la vez al copiar una carpeta. De fábrica, 1 |
| `--verify none` | Se salta la comprobación. Al mover no se acepta |
| `--strict` | Devuelve 1 si Fiu avisa que faltan flujos adicionales, aunque se haya copiado el contenido principal. Volvé a indicarlo al retomar, por ejemplo con `fiu resume 1234 --strict` |

La opción solo cambia el código de salida. El aviso excluye la marca del navegador (`Zone.Identifier`). Los permisos se siguen heredando de la carpeta de destino.

Nunca sobrescribe: los archivos que ya existen quedan como están, y te los informa. El código de salida es 0 si todo se copió, 1 si algo no, 2 si los argumentos o las rutas no sirven, y 130 si se canceló.

## Cómo cuida tus archivos

1. **Primero, un nombre temporal.** Cada archivo se escribe como `.fiu-….tmp` junto a su destino. Lo que tiene su nombre final está entero.
2. **Llega al disco antes de comprobarse.** Fiu le pide a Windows que mande todo al disco, y después lo vuelve a leer con `FILE_FLAG_NO_BUFFERING`. Sin eso, Windows podría contestar desde su propia memoria, y la comprobación no diría nada del disco.
3. **En una copia nueva, el original se lee una sola vez.** Los archivos de hasta 1 MB se comparan byte por byte con lo que se leyó. Con los más grandes, Fiu calcula el BLAKE3 del original mientras se copia, y lo compara con el de la copia.
4. **El nombre se pone sin soltar el archivo.** Fiu comprueba el temporal y lo renombra con el mismo acceso abierto, sin dejar que nadie escriba en él en el medio. Si a último momento apareció un archivo con ese nombre, Windows rechaza el cambio y ese archivo queda como estaba.
5. **Un registro que ayuda, pero al que no se le cree a ciegas.** Anota lo que ya está confirmado, con una suma de control en cada renglón, y se manda al disco cada cinco segundos. Tras un corte repentino, el último minuto se compara de nuevo. Si el registro se pierde, solo hay que leer más.
6. **A los discos los conoce por su identidad**, no por su letra.
7. **Los discos los leen ayudantes que se pueden dejar atrás.** Si el origen no dice nada en 30 segundos, Fiu deja ese archivo y sigue con el próximo. Si es el destino, espera dos minutos y deja la copia para después.
8. **Antes de borrar un original, vuelve a mirar.** Al mover entre discos, vuelve a leer ambos archivos y sus flujos compatibles antes de borrar cada original. Esta segunda comparación puede llevar tiempo en movimientos grandes. Las carpetas las quita solo si quedaron vacías.
9. **Los enlaces se informan, no se siguen.** Así una copia nunca termina en un lugar que no pediste.

### Qué lo hace rápido

- **Varios archivos a la vez, solo donde conviene.** La ventana copia de a ocho entre discos SSD que Windows trata como fijos, y de a uno con discos duros, memorias USB, tarjetas y carpetas de red.
- **Los archivos grandes se superponen.** Entre esos SSD, mientras uno se comprueba, el siguiente ya se está escribiendo.
- **Los archivos chicos van de un tirón.** Se leen, se escriben, se comprueban y reciben su nombre sin volver a abrirlos. En nuestras pruebas, eso los bajó de 6,3 a 1,9 milisegundos cada uno.

## Cómo lo probamos

Esto es lo que pasó Fiu, hasta la versión 1.1.3:

| Prueba | Qué revisa | Resultado |
|---|---|---|
| Windows real | Unas 200 pruebas automáticas en las máquinas con Windows de GitHub, con discos virtuales NTFS, exFAT y FAT32 y una carpeta de red de la misma máquina | Pasan todas |
| Dos horas de interrupciones | Copias detenidas, pospuestas, cerradas a la fuerza o sin disco en momentos al azar, y después retomadas | 11 574 interrupciones sobre 240 425 archivos y 561 GB: ninguno perdido ni dañado |
| Apagones | Windows tirado abajo a propósito 21 veces en una máquina virtual, en NTFS y en exFAT | No se perdió ningún archivo. Nos llevaron a un caso de exFAT donde se podían perder nombres, ya corregido y con su propia prueba. Esto prueba lo que Windows tenía en memoria, no lo que el disco tenía en la suya |
| Cada paso | El programa se cierra a la fuerza en cada paso del motor, uno por uno | Nunca deja medio archivo con su nombre final, y siempre se puede retomar |
| Discos que fallan | Un disco simulado con zonas dañadas, o que deja de contestar | Solo falta lo que no se puede leer |
| Discos lentos | Un disco simulado que escribe a unos 11 MB/s y nunca deja de contestar | La copia termina, y Fiu no dice que el disco no responde |
| Copias alteradas | Se cambia un byte entre la escritura y la comprobación | Siempre lo nota, y el archivo nunca recibe su nombre |
| Nombres que aparecen | Otro programa crea el mismo archivo a último momento | Nunca se sobrescribe |
| Archivos en la nube | Una nube simulada que usa el mecanismo de Windows, y una copia desde un OneDrive de verdad | Pasa |
| Una PC de verdad | 165 GB por vuelta, de un disco interno a un SSD por USB | Todo llegó y se comprobó |
| Instalador | Instala, actualiza con el Explorador abierto y desinstala | Pasa |

La prueba de dos horas se hizo con el código de la 1.1.3. Otras pruebas largas sí encontraron errores, y cada uno se corrigió antes de seguir. El último también estaba en la 1.0.0 y la 1.1.0: al desconectar un disco exFAT justo después de mover una carpeta desde ahí, la carpeta podía reaparecer vacía. No se perdió ningún archivo. Los detalles están en el [plan](docs/plan.md).

## Resultados

Segundos desde que se da la orden hasta que el programa termina. Menos es mejor.

| Programa | Un archivo de 2 GB | 5000 archivos de 4 KB |
|---|---:|---:|
| **Fiu, comprobando** | **4,2 a 5,1** | **6,2** |
| FastCopy 5.12, comprobando | 6,7 | 10,4 |
| TeraCopy 4.0.5, comprobando | 6,6 | 10,5 |
| Fiu, sin comprobar | 2,3 a 2,4 | 4,4 a 6,0 |
| FastCopy 5.12, sin comprobar | 3,1 | 5,3 |
| TeraCopy 4.0.5, sin comprobar | 3,7 | 7,4 |
| Robocopy, sin comprobar | 2,0 a 3,0 | 2,1 |

**Leelos con cuidado:**

- Son apenas una primera mirada, no una comparación formal: una sola máquina virtual con Windows 11 y cuatro núcleos, dentro del mismo disco, el 29 de diciembre de 2026, antes de la versión 1.0.0. Cada número es la mediana de tres vueltas, y hay un rango donde medimos más de una vez.
- Con los archivos chicos, Fiu y Robocopy copiaron de a ocho. De a uno, Fiu tarda 10,7 segundos comprobando, y Robocopy 4,0 sin comprobar.
- Robocopy es más rápido con archivos chicos, y no los comprueba.
- Comprobar tiene su costo. En una PC de verdad, con 165 GB hacia un SSD externo, Fiu 0.0.13 tardó 241 segundos comprobando, y Robocopy 130 sin comprobar. Fue una sola vuelta de cada uno.
- TeraCopy abre una ventana, y eso lleva más o menos un segundo.
- Fiu lo hacemos nosotros, y la prueba también. Podés repetir la comparación con Robocopy usando [`tools/measure.ps1`](tools/measure.ps1). Las [muestras guardadas](docs/resultados) corresponden a pruebas anteriores con archivos grandes de 256 MiB. No alcanzan para reproducir esta tabla. No conservamos las de FastCopy y TeraCopy.

## Límites conocidos

- **Las carpetas compartidas de otra computadora** todavía no se probaron. Una carpeta de red de la misma computadora, sí.
- **La memoria interna del disco.** Fiu le pide al disco que guarde todo antes de releerlo, pero no puede confirmar que lo haya hecho. Todavía no probamos cortar la corriente de verdad. Al mover importa más, porque después el original ya no está.
- **Sin comprobar,** un corte de luz justo después de copiar puede perder lo que Windows todavía no había escrito.
- **En exFAT,** un corte de luz en el instante exacto de reemplazar un archivo puede dejar el disco sin ninguno de los dos nombres. NTFS lo evita.
- **Los permisos no viajan:** cada copia toma los de la carpeta a la que llega.
- **Los teléfonos conectados por cable** no funcionan con Fiu, porque Windows no los trata como discos. Su tarjeta de memoria, en un lector, sí.
- **Si se desconecta el origen** a mitad de un archivo grande, ese archivo empieza de nuevo. Si es el destino, sigue desde donde iba.
- **Un disco muy lento que sigue contestando** no se salta.
- **Deshacer en el Explorador** (<kbd>Ctrl</kbd>+<kbd>Z</kbd>) no deshace las copias de Fiu, y un archivo reemplazado no va a la Papelera.
- **Los lectores de pantalla** solo se enteran del estado por el título de la ventana. Los botones funcionan con el teclado, pero no se anuncian.

## Tecnología

| Tecnología | Qué hace acá |
|---|---|
| [Rust](https://www.rust-lang.org) | Todo el programa, compilado a código nativo, sin runtime ni framework de interfaz |
| [BLAKE3](https://github.com/BLAKE3-team/BLAKE3) | Comprobar que las copias grandes son iguales al original |
| [windows-rs](https://github.com/microsoft/windows-rs) | Acceso directo a la API de Windows |
| `CopyFile2` de Win32 | Copiar los archivos de más de 1 MB que no le tocan al motor de abajo, con progreso y pausa |
| Un motor propio | Los archivos chicos, los de 16 MB o más cuando se comprueban, y lo que falta de uno grande que se cortó |
| Win32 y GDI | La ventana, dibujada por Fiu |
| COM | La extensión que le pasa a Fiu las copias del Explorador |
| [NSIS](https://nsis.sourceforge.io) | El instalador |
| Docker y MinGW-w64 | Revisar el código para Windows desde Linux |
| GitHub Actions | Compilar y probar en Windows real |

BLAKE3 y windows-rs son sus únicas dependencias directas al funcionar. Se compila con control de desbordes, y cada bloque `unsafe` tiene que explicar por qué es seguro, o la revisión falla.

## Estructura

| Carpeta | Contenido |
|---|---|
| `crates/core` | El motor de copia, el registro y todo lo que habla con los discos |
| `crates/fiu` | La línea de comandos |
| `crates/window` | La ventana |
| `crates/shell` | La extensión que le pasa a Fiu lo que se copia y se mueve en el Explorador |
| `crates/lab` | El banco de pruebas: fallas a pedido y discos virtuales. Nunca se distribuye |
| `installer` | El instalador |
| `arte` | Logo, animación e icono |
| `tools` | Guiones para revisar, empaquetar y medir |
| `docs` | El [plan](docs/plan.md), con cómo se probó cada parte, y las [mediciones](docs/resultados) |

El código y sus comentarios están en inglés.

## Compilar

Para revisar el código solo hacen falta Linux y Docker:

```bash
tools/check.sh   # formato, revisión para Windows y las pruebas que no lo necesitan
```

Para compilarlo, en Windows con Rust:

```powershell
cargo build --release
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

El [flujo de pruebas](.github/workflows/tests.yml) las corre en GitHub, y también arma el instalador.

## Hoja de ruta

- [x] Cimientos y banco de pruebas en un Windows real
- [x] Copia local segura, desde la línea de comandos
- [x] Comprobación que lee del disco y no de la memoria
- [x] Retomar después de una interrupción
- [x] Discos USB, y una primera comparación con otros copiadores
- [x] La ventana: arrastrar, mirar, pausar
- [x] Mover
- [x] Integración con el Explorador
- [x] Discos dañados y archivos en la nube
- [x] Lista de archivos, y varias copias a la vez
- [x] [Página web](https://fiu.centeran.com/es/)
- [x] Primera versión pública

**Lo próximo: lo que otros copiadores hacen y Fiu todavía no**

En este orden, y cada cosa recién cuando pase sus pruebas:

- [ ] **Archivos de sumas de comprobación.** Guardar las sumas de una copia en un archivo, y usarlo después para comprobar que nada cambió
- [ ] **Varios destinos a la vez.** Una sola copia a dos discos o más, y cada uno se comprueba por su cuenta
- [ ] **Archivos en uso por otro programa.** Copiarlos desde una instantánea de Windows, solo si lo pedís, porque necesita permisos de administrador
- [ ] **Cambiar el tamaño de la ventana.** Hoy lo decide Fiu
- [ ] **Linux.** Primero la línea de comandos, con copias comprobadas. La meta es una primera versión experimental en febrero de 2027 ([#49](https://github.com/reiterstahl/fiu/issues/49))
- [ ] **macOS.** El motor habla directo con Windows, así que necesita uno propio y es lo que más va a tardar

**Lo que falta demostrar**

- [ ] Una carpeta compartida en otra computadora
- [ ] Un corte de luz de verdad, con un disco de verdad
- [ ] Firma de código
- [ ] Una comparación con otros copiadores en computadoras de verdad, que cualquiera pueda repetir

## Licencia

Fiu es software libre bajo la [GPL-3.0](LICENSE): podés usarlo, estudiarlo, compartirlo y modificarlo. Si distribuís tu propia versión, tenés que compartir su código con la misma licencia.
