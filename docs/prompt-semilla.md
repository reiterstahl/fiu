# Motor de copias en Rust para Windows | Semilla para Codex

Actuá como responsable de ingeniería de una utilidad de escritorio de alto rendimiento. Leé las instrucciones y el estado del repositorio, respetá el trabajo existente y ejecutá el hito 1 de principio a fin. Si el repositorio está vacío, inicializá un paquete de Rust estable con biblioteca y binario. Usá `copia` como nombre provisional si todavía no hay uno. Escribí el código en inglés y explicame los resultados en español.

## Qué quiero construir

Quiero una aplicación Windows ligera, de apertura inmediata, para copiar y mover archivos con confianza. El usuario debería poder arrastrar 300 GB de videos, seguir trabajando, entender qué se está copiando y recuperar la transferencia después de una interrupción. La misma aplicación debe resolver bien 100 000 archivos pequeños. La interfaz propia y la CLI compartirán el motor.

**Medí el tiempo desde que el usuario da la orden hasta que puede usar los archivos con la verificación que eligió.** Importan también el tiempo hasta el primer archivo disponible, los archivos por segundo, la memoria y la capacidad de cancelar. Un pico de GB/s aislado dice poco sobre la experiencia.

Tres escenarios guían el diseño futuro.

| Escenario | Pregunta que vamos a medir |
| --- | --- |
| Kingston FURY Renegade G5 y Samsung 990 Pro | ¿Cuánto cuesta nuestra capa de coordinación al copiar un único archivo grande entre discos? |
| Colección de VideoCat en USB | ¿Podemos retomar una copia interrumpida sin repetir archivos confirmados ni confundir dos discos que usan la misma letra? |
| Miles de archivos por SMB hacia otra computadora | ¿Qué nivel de concurrencia oculta la latencia antes de que empiece a perjudicar al servidor? |

## Hito 1. Una copia local que ya pueda probar

Entregá una CLI funcional para Windows 11 x64 y NTFS local. Trabajá con datos sintéticos en directorios de prueba propios. Los escenarios anteriores son referencias de diseño. Reservá los discos reales, la red y las colecciones personales para pruebas posteriores autorizadas.

```powershell
copia copy .\muestra\video.mkv .\salida\video.mkv --verify blake3
copia copy .\muestra .\salida --jobs 4 --verify none
```

- El destino es la ruta final exacta. Un directorio copia su contenido y sus subdirectorios vacíos bajo la raíz indicada. Permití combinar directorios existentes. Si un archivo ya existe, conservá su contenido, informá el conflicto y seguí con los demás. Ante tipos incompatibles, reportá la ruta afectada.
- `--jobs` acepta 1 a 32 archivos simultáneos y empieza en 1 por defecto. `--verify` acepta `none` por defecto o `blake3`. Son parámetros iniciales para experimentar. Probá que la ayuda describa estos valores.
- Mostrá actividad desde la enumeración. Mientras se descubren archivos, usá cantidades acumuladas. Limitá el refresco a unas cinco veces por segundo y evitá una línea por archivo exitoso. Al terminar, informá publicados, verificados, conflictos, errores, bytes publicados y tiempo total. Incluí la ruta, etapa y código del sistema en cada error.
- Usá los siguientes códigos de salida. `0` completo, `1` incompleto por errores o conflictos, `2` argumentos o raíces inválidas y `130` cancelación. Capturá Ctrl+C y dejá de programar trabajo. Conservá los archivos ya publicados.

## Diseño mínimo

Mantené la lógica de copia en la biblioteca. La CLI interpreta argumentos, escucha eventos y presenta el resultado. Aislá las llamadas Win32 en un módulo pequeño con bindings mantenidos, por ejemplo `windows-sys`. Justificá cada bloque `unsafe` con las garantías de vida útil, punteros e hilos. Evitá que un pánico cruce una llamada de retorno nativa.

Enumerá incrementalmente con una cola acotada y un grupo fijo de trabajadores. Cada trabajador procesa un archivo a la vez. Hacé que la cancelación desbloquee al productor aunque la cola esté llena. Conservá contadores de 64 bits y limitá también la memoria de eventos y errores. Empezá con hilos estándar.

Usá `CopyFile2` como primera implementación por su progreso y cancelación. `std::fs::copy` ya usa `CopyFileEx` en la implementación actual de Rust para Windows. Usala como referencia en el banco de pruebas, únicamente con destinos nuevos y controlados. Dejá las opciones nativas de reanudación y E/S sin búfer para experimentos independientes.

## Contrato de integridad

1. **Validar antes de crear.** Rechazá raíces idénticas o solapadas, incluido un destino aún inexistente dentro del origen. Resolvé los ancestros existentes y contemplá alias, mayúsculas y enlaces duros mediante identidad de volumen y archivo cuando corresponda. Conservá las rutas como `Path` y `OsStr`. Rechazá explícitamente puntos de reanálisis, incluidas junctions, en los componentes recorridos. Informá elementos incompatibles sin seguirlos.
2. **Copiar en privado.** Creá el temporal junto al destino con nombre corto y único. Pasá `COPY_FILE_FAIL_IF_EXISTS` a `CopyFile2`. Una colisión nunca otorga propiedad sobre ese archivo. Mantené abierto el origen con lectura compartida, excluyendo escritura y borrado durante la operación. Si está ocupado, reportalo. Comprobá el tamaño del flujo principal incluso con `none`.
3. **Verificar cuando se solicite.** Con `blake3`, leé en bloques acotados el origen estable y el temporal terminado, calculá ambos hashes con el crate oficial y comparalos antes de publicar. Permití cancelar durante la verificación. Identificá su alcance como contenido del flujo principal. Probá que NTFS conserve los flujos alternativos de un archivo y documentá el alcance de atributos, marcas de tiempo y permisos. Una relectura puede provenir de caché. La durabilidad ante cortes eléctricos queda fuera de este hito.
4. **Publicar sin sobrescribir.** Renombrá el temporal en el mismo directorio con una operación que falle si ya existe el destino, incluso si apareció durante la copia. Por ejemplo, `SetFileInformationByHandle` con `FileRenameInfo` y `ReplaceIfExists = FALSE`. Un chequeo `exists()` previo es insuficiente. Contá el archivo como publicado únicamente después del éxito de esa operación.
5. **Fallar de forma recuperable.** Ante error o cancelación, limpiá solo el temporal propio cuya identidad puedas confirmar. Si falla la limpieza, indicá la ruta. Un cierre abrupto puede dejar un temporal identificable. Evitá barridos por extensión. El origen y los destinos preexistentes deben quedar intactos.

## Cómo demostrar que funciona

Implementá pruebas reproducibles de integración que pasen por la CLI y pruebas específicas para los fallos difíciles de provocar. Usá puntos de sincronización deterministas en pruebas para simular carreras, sin depender de pausas arbitrarias.

| Prueba | Resultado exigido |
| --- | --- |
| Cero bytes, Unicode, ruta larga, subcarpetas vacías y archivo con ADS en NTFS | Árbol, contenido y flujos esperados. Verificá el resultado con una lectura independiente. |
| Mismo archivo por alias, destino anidado o junction circular | Rechazo sin truncar datos ni recursión infinita. |
| Crear un destino con contenido centinela justo antes del renombrado | El centinela queda idéntico y se informa conflicto. |
| Alterar un byte del temporal manteniendo el tamaño antes del hash | La verificación falla y el nombre final queda libre. |
| Cancelar con la cola llena, simular disco lleno y bloquear el origen | Cada caso termina sin bloqueos ni archivos finales parciales. El resumen y el código de salida reflejan el resultado. |

## Primer experimento de rendimiento

Incluí un script pequeño de PowerShell para repetir el ensayo en modo `release`. Generá fuera del cronómetro un archivo de 256 MiB y un árbol de 5 000 archivos de 4 KiB con datos reproducibles. Usá un directorio nuevo por ejecución, comprobá espacio y limpiá únicamente los datos creados por el ensayo. Estas cargas cortas sirven para detectar regresiones y medir sobrecarga. Para medir velocidad sostenida habrá que ampliar el conjunto.

- Compará `copia` con 1, 4 y 8 trabajadores frente a un recorrido sencillo con `std::fs::copy` y Robocopy con `/E /COPY:DAT /R:0 /W:0 /MT:1` y `/MT:8`. Reducí la salida de consola por igual. Interpretá los códigos de Robocopy según su documentación y validá el árbol final independientemente.
- Para comparar velocidad de copia, usá `--verify none`. Medí aparte el tiempo total con BLAKE3. Excluí del cronómetro la validación independiente del ensayo. Registrá diferencias de comportamiento entre herramientas, incluida la publicación mediante temporal.
- Alterná el orden, repetí al menos tres veces por configuración y guardá las muestras en CSV. Reportá mediana y rango, tiempo hasta la primera publicación cuando sea observable, MiB/s y archivos/s. Anotá hardware disponible, volumen, versiones y efecto posible de la caché. Registrá CPU y memoria máxima si podés medirlas de forma fiable.
- ¿Qué opción reduce el tiempo de los archivos pequeños y cuánto cuesta el camino seguro en el archivo grande? Si la diferencia queda dentro de la variación observada, informala como inconclusa. Mantené configurables los valores que dependan del dispositivo.

## Cierre de esta entrega

Ejecutá `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` y `cargo build --release`. Corrigí los fallos y ejecutá el ensayo si disponés de Windows con NTFS. En otro entorno, avanzá con lo compilable, probá la lógica portable e indicá exactamente qué falta validar en Windows.

Entregame el código, un README breve con dos comandos reproducibles, pruebas y resultados reales con sus límites. Terminá con una recomendación de ingeniería basada en la medición. Si falta evidencia, indicá el experimento que resolvería la duda.

## Después del hito 1

Estas son prioridades futuras. Cerrá la primera entrega antes de implementarlas.

1. **Recuperación por archivo.** Registro persistente de operaciones, identificación de volúmenes y reconciliación tras un cierre entre el renombrado y la actualización del registro. Revalidar antes de reutilizar resultados. Para probarlo con volúmenes de ensayo, interrumpir el trabajo, asignar a otro disco la letra original y comprobar que el motor espere al disco correcto. Al reconectarlo, debe recuperar lo confirmado sin duplicarlo. Luego estudiar reanudación dentro de un archivo grande.
2. **Velocidad según la carga.** Comparar con TeraCopy y FastCopy en USB, NVMe y SMB. Evaluar calcular BLAKE3 durante la lectura y releer solo el destino. Medir el ahorro de una segunda lectura del origen frente al costo de gestionar búferes y preservar flujos. Explorar concurrencia adaptativa por dispositivo con límites compartidos entre trabajos.
3. **Mover e integrar.** En el mismo volumen, priorizar renombrado. Entre volúmenes, exigir verificación, publicación, confirmación de persistencia según el medio y revalidación del origen antes de borrarlo. Ante incertidumbre, conservar ambas copias. Después, interfaz nativa compacta, cola visible e integración con el Explorador.

## Referencias de ingeniería

- [Rust, comportamiento de std::fs::copy](https://doc.rust-lang.org/std/fs/fn.copy.html)
- [Microsoft, CopyFile2](https://learn.microsoft.com/en-us/windows/win32/api/winbase/nf-winbase-copyfile2), [opciones](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-copyfile2_extended_parameters) y [cancelación](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ne-winbase-copyfile2_message_action)
- [Microsoft, identidad de archivo](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_id_info) y [renombrado sin reemplazo](https://learn.microsoft.com/en-us/windows/win32/api/winbase/ns-winbase-file_rename_info)
- [Microsoft, Robocopy](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/robocopy) y [rendimiento en SMB](https://learn.microsoft.com/en-us/troubleshoot/windows-server/networking/slow-smb-file-transfer)
- [BLAKE3, implementación oficial en Rust](https://github.com/BLAKE3-team/BLAKE3)
- [FastCopy, estrategias de copia y verificación](https://fastcopy.jp/help/fastcopy_eng.htm), [TeraCopy, colas por dispositivo](https://ideas.codesector.com/p/queue-system) y [verificación](https://support.codesector.com/en/articles/8789942-copying-and-verifying-files)
