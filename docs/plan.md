# Plan de Fiu

Este documento ordena el trabajo, cuenta cómo se probó cada parte y junta lo que falta decidir. Sale de una primera idea del proyecto, y más abajo dice qué cambió respecto de ella.

**Regla para avanzar:** una fase se cierra cuando sus pruebas pasan en Windows real. Si algo pone en riesgo un archivo, se arregla antes de seguir.

## Fases

### 0. Cimientos

Un proyecto donde equivocarse sea barato, antes de escribir el motor.

- Paquetes de Rust: `fiu-core` (la lógica de copia), `fiu` (la línea de comandos) y `fiu-lab` (el banco de pruebas, que nunca se distribuye).
- Pruebas automáticas en Windows real. Wine no sirve para esto: no reproduce NTFS.
- Discos virtuales que se crean y se tiran en cada corrida, para llenar un disco, desconectarlo o cambiarle la letra sin tocar uno de verdad.
- Puntos de falla dentro del motor, para que una prueba pueda interrumpirlo en un paso exacto.

**Se cierra cuando** una prueba crea un disco virtual, lo llena, lo desconecta y limpia todo sola. ✔ 29/12/2026, en NTFS y exFAT.

### 1. Copia local segura

En cuatro entregas que se pueden revisar por separado.

| Entrega | Qué queda funcionando |
|---|---|
| 1a. Un archivo ✔ | Temporal, copia, comprobación y nombre final sin sobrescribir. Cancelar con Ctrl+C |
| 1b. Una carpeta ✔ | Recorrido con memoria acotada, de 1 a 32 archivos a la vez, resumen y códigos de salida |
| 1c. Los casos difíciles ✔ | Rutas solapadas, enlaces, disco lleno, archivo ocupado, destino que aparece a último momento, byte alterado |
| 1d. La medición ✔ | Comparación con `std::fs::copy` y Robocopy, con todas las muestras en CSV |

**Se cierra cuando** pasan sus pruebas y hay resultados medidos en Windows. ✔ 29/12/2026. Las [mediciones](resultados/) son de un equipo compartido de GitHub: falta repetirlas en una PC de verdad.

### 2. Comprobación de verdad

La fase 1 deja afuera cosas que para Fiu son centrales. Van enseguida, antes de sumar funciones.

- Mandar los datos al disco antes de dar un archivo por terminado.
- Volver a leer la copia sin pasar por la memoria de Windows.
- Medir cuánto cuesta y recortarlo: calcular BLAKE3 mientras se copia ahorra una segunda lectura del original.

**Se cierra cuando** una prueba demuestra que lo comparado salió del disco y no de la memoria de Windows. ✔ 29/12/2026, en NTFS y exFAT.

El criterio original era cambiar un byte del disco virtual a espaldas de Windows, pero Windows no deja tocar la imagen de un disco conectado. En su lugar, la prueba lee el contador de bytes del propio disco: al comparar un archivo de 20 MiB salen 20 MiB del disco, y al leerlo de la forma normal, cero. El original se lee una sola vez.

**Lo que cuesta**, en el equipo compartido de GitHub, cuyo disco va por la red y admite pocas operaciones por segundo:

| Carga | Sin comprobar | Comprobando en memoria (fase 1) | Comprobando en el disco |
|---|---|---|---|
| Un archivo de 256 MiB | 0,14 s | 0,33 s | 2,8 s |
| 5000 archivos de 4 KiB | 5,9 s | 8,4 s | 36,6 s |

La primera columna engaña: esos programas terminan cuando los datos todavía están en la memoria. Se probó asegurar los archivos chicos en grupos de 16 y de 64, y con las formas más livianas que ofrece Windows. En ese disco la mejora fue de un 30 % o menos, así que cada archivo se asegura por separado, que es lo más simple. La decisión se revisa con mediciones en discos reales.

### 3. Retomar

- Registro en disco de cada operación, que sobreviva a un corte en cualquier punto.
- Reconocer el disco por su identidad y no por su letra.
- Al volver, revisar lo confirmado antes de confiar en ello.
- Que la PC no se duerma a mitad de una copia, y avisar si alguien la apaga.

**Se cierra cuando** se mata el proceso en cada paso del motor, cientos de veces, y siempre retoma sin perder, duplicar ni dañar nada. ✔ 29/12/2026: más de 200 veces en cada corrida, la mitad en momentos al azar.

Cómo quedó:

- **El registro ayuda, pero no manda.** Solo ahorra volver a leer lo que se sabe bien copiado. Lo que falta, está dañado o genera dudas se compara de nuevo, byte por byte. Por eso puede perderse entero sin poner en riesgo un archivo.
- **Después de un corte, el último minuto queda en duda.** Un disco puede decir que guardó algo y perderlo en un apagón.
- **Si alguien cambió un archivo entre medio, se respeta.** Se informa y no se toca.
- **Un disco se reconoce por su identidad.** La prueba le da su letra a otro disco que tiene una carpeta con el mismo nombre: Fiu no escribe ahí, y sigue cuando vuelve el correcto con otra letra.
- **Los temporales llevan el número de su copia,** así que al retomar se borran solo los propios.

Se guarda en `%LOCALAPPDATA%\Fiu\unfinished`, con la ruta del origen y del destino, y se borra al terminar.

#### Dentro de un archivo grande

Hecho el 29/12/2026, para los archivos de 16 MiB o más:

- **No se confía en ningún número anotado.** El registro solo dice qué temporal es de qué archivo. Al volver, Fiu lee del disco lo que ya había, lo compara con el original y sigue desde el primer bloque distinto. Por eso sirve igual después de un apagón, y si el original cambió, la copia es del nuevo.
- **`CopyFile2` alcanzaba para la primera parte.** Lo que falta lo copia un motor propio, que lee un disco y escribe en el otro al mismo tiempo. Desde la 1.1.2, si la copia se comprueba, ese motor la hace entera (ver «Discos lentos»).
- **Windows borra lo copiado si se le pide «detener»,** al revés de lo que dice su documentación. Solo lo deja si se le dice que es una pausa, y entonces escribe sus propias notas sobre el comienzo del archivo. Fiu guarda ese comienzo en memoria y lo repone. `crates/lab` lo comprueba en cada corrida.
- **Probado** ✔ posponiendo varias veces seguidas, matando el proceso en momentos distintos, dañando a propósito lo que ya había, y desconectando el origen o el destino en NTFS, exFAT y una carpeta de red.
- **Si el servidor no suelta el archivo** después de un corte, Fiu espera un minuto. Si no alcanza, lo copia de nuevo y avisa del temporal que quedó.
- **Lo que empieza de nuevo:** los archivos comprimidos, cifrados o dispersos de NTFS, y los que tienen atributos extendidos.

De paso aparecieron tres errores, ya corregidos. Una copia a la raíz de una carpeta de red no se anotaba, así que no se podía retomar. Cancelar un reintento podía dar por seguros archivos que un corte había dejado en duda. Y la ventana podía decir que había comprobado cuando no lo había hecho. Los dos últimos los encontró Chatcito al revisar el código.

#### Discos que fallan en parte

Lo pidió Rolo el 30/12/2026: en un disco gastado a veces fallan unos sectores o un solo archivo, y otros copiadores se quedan pegados hasta que uno desconecta el disco. La regla: **un archivo que no se puede leer no se copia, se informa, y Fiu sigue con los demás.**

Se probó con un disco de mentira (`crates/lab/src/failing.rs`) que Windows ve como uno de verdad, y que falla donde se le pide. Lo que enseñó:

- **Un sector dañado**: Windows insiste 9 veces por su cuenta y después avisa. Fiu no insiste más: anota el archivo y sigue.
- **Un disco que no contesta**: no vuelve ni la lectura ni la orden de cancelarla. Ni siquiera se puede cerrar el programa del todo hasta que el disco responde o se desconecta. Por eso todo lo que toca un disco lo hace un ayudante aparte, al que Fiu puede dejar atrás.

Cómo quedó, desde la 0.0.11:

| Qué pasa | Qué hace Fiu |
|---|---|
| El origen no puede leer una parte | Ese archivo no se copia, se explica, y sigue con el resto ✔ |
| El origen no contesta en 30 segundos | Deja ese archivo de lado y sigue. Las veces siguientes espera 10. El margen es para un disco dormido, que tarda en arrancar. Si el disco entero avanza a menos de 1 MB/s, espera cuatro veces más ✔ |
| El disco sigue ocupado con lo que se dejó atrás | Espera sin culpar a otro archivo, hasta 10 minutos. Si no vuelve, la copia queda para después ✔ |
| El destino no contesta en 2 minutos | La copia queda para después: sin destino no tiene sentido seguir. Se le da más tiempo porque un USB barato y sano puede hacer pausas largas al escribir. Si Windows dice que el disco está trabajando, hasta 10 minutos ✔ |
| Alguien toca «Detener» mientras tanto | Termina en unos 2 segundos si el mudo es el origen, y en unos 3,5 si es el destino ✔ |
| Se retoma la copia | El archivo que dio problemas va al final ✔ |
| Se estaba moviendo | No se borra ningún original ✔ |

Lo que falta:

- Un disco que contesta, pero lentísimo, no se salta: mientras avance, Fiu lo espera.
- Al borrar los originales y al mover dentro de un mismo disco todavía no hay ayudante: ahí un disco mudo sí puede detener a Fiu. En el primer caso, todo ya está leído y copiado.
- Probarlo con un disco gastado de verdad.

#### Discos lentos

El 1/1/2027, una persona contó en Reddit que Fiu decía «El disco no responde» en una mini PC con un Intel N95 y un solo SSD barato, copiando dentro del mismo disco ([#40](https://github.com/reiterstahl/fiu/issues/40)). Se reprodujo con un disco simulado que escribe a unos 11 MB/s y siempre contesta.

Qué se encontró, con la 1.1.1:

- **Al final:** con 150 MB, 10,6 s sin avance mientras Windows escribía lo que tenía en memoria, y el aviso 6,5 s en pantalla.
- **Por la mitad:** con 1,1 GB dentro de un disco lento solo para escribir, Windows recibe cerca de 1 GB y se queda 54 s sin aceptar más, con el aviso 50 s en pantalla.
- **Y algo peor:** si el atasco dura demasiado, daba el destino por caído y cortaba la copia, con el disco trabajando. Se vio a los 20 s con la espera acortada a 5 s. Con la normal harían falta unos 2 minutos: es un cálculo, no una medición. No se saltó ni se dañó ningún archivo.

Qué se corrigió, en la 1.1.2 (PR #41):

- **Los archivos de 16 MiB o más que se comprueban los copia el motor propio desde el principio,** directo al disco. Así no se junta nada en memoria y lo que cuenta como copiado ya está escrito. Los especiales (comprimidos, cifrados, dispersos o con atributos extendidos), las copias sin comprobar y las que van dentro de una misma carpeta de red siguen con `CopyFile2`.
- **«No responde» mira primero si el disco se mueve.** Windows lleva la cuenta de los bytes que lee y escribe cada disco. Si crece, no hay aviso ni se lo da por caído. En la red no existe ese número, y se espera según lo que falte escribir.
- **«Terminando de escribir en el disco»** aparece cuando solo falta eso.

Las opciones, con 2 GB en el disco normal de una máquina virtual (mediana de tres vueltas, con un prototipo): como estaba, 4,69 s; vaciar cada 32 MB, 4,60 s; **el motor propio, 3,53 s**; `COPY_FILE_NO_BUFFERING`, 3,91 s, pero leía dos veces el origen. En el disco lento, el motor propio no hizo pausas.

Antes y después, mezclando las dos versiones al azar, siete vueltas, mediana en segundos:

| Copia | 1.1.1 | 1.1.2 |
|---|---|---|
| 2 GB, comprobando, de a uno / 8 a la vez | 4,17 / 4,16 | 3,48 / 4,20 |
| 2 GB, sin comprobar, de a uno / 8 a la vez | 1,62 / 1,49 | 1,82 / 1,53 |
| 5000 de 4 KB, comprobando, de a uno / 8 a la vez | 8,67 / 5,58 | 8,44 / 5,36 |
| 5000 de 4 KB, sin comprobar, de a uno / 8 a la vez | 5,89 / 3,81 | 5,88 / 3,86 |

Medir primero una versión entera y después la otra había dado una pérdida falsa de un 30 %: la máquina virtual cambia de velocidad. Hay que intercalarlas.

Al revisar la 1.1.2 aparecieron dos cosas más, corregidas en la 1.1.3 (PR #44):

- **«Posponer» tardaba mucho en FAT32 y exFAT.** El archivo a medias tiene su tamaño final desde el principio, y Windows rellena con ceros lo que falta antes de soltarlo. Con 300 MB en un disco de unos 10 MB/s eran 26 s, contra 3,7 s en la 1.1.1. Ahora Fiu lo recorta antes a lo que ya escribió: 5,2 s en FAT32 y 0,4 s en exFAT, con 200 MB. En NTFS no pasaba.
- **En un disco que se arrastra se saltaban archivos sanos.** Con el origen y el destino en el mismo disco, a unos 100 KB/s, leer 1 MB puede tardar más de 30 s solo por esperar su turno. También pasaba en la 1.1.1. Ahora Fiu espera hasta 2 minutos si Windows dice que el disco avanza, pero a menos de 1 MB/s. A cambio, un sector dañado en un disco así de lento tarda más en dejarse de lado.

Lo que falta:

- Probarlo en un SSD lento de verdad, y en una carpeta de red lenta de otra computadora.
- Sin comprobar, la copia la sigue haciendo Windows: en un disco lento el avance puede quedarse quieto, aunque sin el aviso.
- Ver si, al desconectar el origen a mitad de un archivo grande que se comprueba, ahora también sigue desde donde iba. Ya no lo copia `CopyFile2`, que era quien lo borraba, pero no se midió.

### 4. USB, red y velocidad

- Discos exFAT y carpetas de red, con sus límites explicados a quien los usa.
- Comparación con TeraCopy, FastCopy, Robocopy y el Explorador.
- Cuántos archivos a la vez conviene en cada tipo de disco.
- Retomar dentro de un archivo grande ✔ (ver la fase 3).

**Se cierra cuando** los tres escenarios (un archivo grande entre discos, una colección en USB y miles de archivos por la red) tienen resultados publicables.

Hecho el 29/12/2026, sin tocar equipos reales:

- **Carpetas de red** ✔, con una que Windows comparte consigo mismo: copia en los dos sentidos, no sobrescribe, y si el servidor desaparece espera y retoma.
- **Una carpeta copiada dentro de sí misma por la red** ✔. Con otro nombre no se nota antes de empezar, así que Fiu se detiene al encontrarse con su propio destino.
- **Archivos de 4 GiB o más en FAT32** ✔. Windows dice «no hay espacio» aunque el disco esté vacío. Fiu explica la verdadera causa.

La comparación, el 29/12/2026, en un Windows 11 virtual de 4 núcleos, dentro del mismo disco. Segundos desde la orden hasta que el programa termina; la mediana de 3 vueltas:

| | Un archivo de 2 GB | 5000 archivos de 4 KB |
| --- | --- | --- |
| **Fiu, comprobando** | 4,2 a 5,1 | 6,2 (8 a la vez), 10,7 (de a uno) |
| FastCopy 5.12, comprobando | 6,7 | 10,4 |
| TeraCopy 4.0.5, comprobando | 6,6 | 10,5 |
| **Fiu, sin comprobar** | 2,3 a 2,4 | 4,4 a 6,0 |
| FastCopy, sin comprobar | 3,1 | 5,3 |
| TeraCopy, sin comprobar | 3,7 | 7,4 |
| Robocopy, sin comprobar | 2,0 a 3,0 | 2,1 (8 a la vez), 4,0 (de a uno) |

Es una máquina virtual y son tres vueltas: sirve para saber que Fiu no se queda atrás, no para anunciar cifras. TeraCopy abre una ventana, que cuesta más o menos un segundo. Se repite con `tools\measure.ps1`.

Falta, y necesita otro equipo: probar una carpeta de otra computadora.

**Medido: la baja a mitad de camino en un SSD externo por USB4.** Rolo la vio el 29/12/2026 al copiar 158 GB. El 30/12/2026 se midió en su PC, con 11 archivos y 165 GB desde el disco interno, tres minutos de descanso entre copias y una máquina virtual de pruebas trabajando de fondo (unos 20 MB/s):

| Copia | Tiempo | Escritura al empezar | Dónde baja | Escritura después |
|---|---|---|---|---|
| Fiu comprobando | 266 s | 1,3 a 1,6 GB/s | cerca de 110 GB | 0,5 a 1,2 GB/s |
| Robocopy `/J` | 130 s | 1,4 GB/s | cerca de 148 GB | 0,4 GB/s |
| Fiu sin comprobar | 139 s | 1,4 a 1,9 GB/s | cerca de 147 GB | 0,3 a 0,5 GB/s |

- **La baja es del disco.** Robocopy cae casi en el mismo punto que Fiu sin comprobar: es lo esperable cuando se llena la caché rápida. Comprobando cae antes, y no se sabe por qué: fue la primera copia, y además relee mientras tanto.
- **La diferencia de tiempo es la relectura.** Los dos archivos grandes van a la par: se escriben juntos, y después se releen juntos sin que nadie escriba. La relectura va a 1,5 GB/s, que es lo máximo que ese disco dio leyendo, con cualquier tamaño de bloque y cantidad de lecturas a la vez.
- **Se puede ganar tiempo.** Ese SSD leyó a 1,4 GB/s mientras escribía a 1,2 GB/s. Desde la 0.0.13, un archivo grande que ya está escrito deja su turno: mientras se relee, se escribe otro. Son dos escribiéndose a la vez como máximo, y cuatro contando los que se releen. Solo entre discos sin partes móviles. En la máquina virtual no se nota diferencia (una vuelta de cada una, de 26 a 29 segundos).
- **Medido con la 0.0.13, el mismo día y con los mismos 165 GB: 241 s contra 266 s.** Mientras dura la caché la ganancia es mayor: a los 90 segundos había 113 GB escritos y 80 releídos, contra 82 y 60. Cuando se llena, cerca de los 116 GB, el disco reparte entre las dos cosas y la ventaja se va. No se acerca a los 130 s de Robocopy, que no comprueba. Es una sola vuelta de cada una.
- **Falta saber si conviene escribir de a uno o de a dos.** Se intentó con 75 GB, pero la primera empezó con la caché sin recuperar después de 3 minutos de descanso (240 s contra 92 s), así que no sirve para comparar. Para repetirlo hay que dejar descansar el disco mucho más.
- **El equipo:** Samsung 990 EVO Plus de 4 TB, con 497 GB libres, en una caja ASUS TUF Gaming A2 de 20 Gbps. Los 1,5 GB/s de lectura son razonables para esa caja, que llega hasta 2.

### 5. La ventana

- Arrastrar, ver qué se está copiando, pausar, cancelar y retomar. Varias copias en cola.
- Si un archivo ya existe: conservar los dos con otro nombre, reemplazar u omitir. Mientras la persona decide, lo demás se sigue copiando.
- La pregunta muestra los dos archivos lado a lado ✔ desde la 0.0.12 ([maqueta](https://claude.ai/artifact/F7GL5CwRwtwLEkvG3fbanS)): miniatura, fecha y tamaño, con el más reciente y el más grande resaltados, la diferencia en palabras y qué queda con cada botón antes de tocarlo.
- El nombre al conservar los dos se elige en el menú «…» ✔: `archivo (2).jpg`, `archivo-001.jpg` o `archivo_001.jpg`.
- Las miniaturas las hace otro proceso de Fiu ✔. Abrir una foto o un video ejecuta código de otros programas, que puede fallar o no volver, y eso no debe llevarse la copia. Ese proceso se cierra antes de tocar los archivos. Lo que está solo en la nube muestra su ícono, para no descargarlo. Al mover dentro de un mismo disco, el que llega también muestra solo su ícono.
- Al reemplazar, el archivo anterior se va solo cuando el nuevo ya está comprobado.
- La [maqueta aprobada](https://claude.ai/artifact/Tu8Ro9YimiLEofgKgXPxPG): una ventana pequeña y discreta, con la velocidad real dibujada en el fondo, sin quitarle tiempo a la copia.
- Lo comprobado va en verde ✔ desde la 0.0.13. Cuando ya está todo copiado y solo falta releer, el verde avanza sobre el color elegido, y al terminar bien queda todo verde. Si algo no se comprobó, no se usa.
- El final no se arrastra ✔ desde la 0.0.13. Al terminar, la ventana se redibujaba 5 veces por segundo y el brillo seguía andando a un cuarto de su velocidad; ahora se detiene con suavidad. Se cierra a los 2 segundos, o a 1,4 si la abrió el Explorador (antes 4 y 2,5).
- Ventana Win32 directa, en español e inglés, clara y oscura, como Zas y Pidi.
- La interfaz no toca archivos: le pide todo al mismo motor de las fases anteriores.

**Se cierra cuando** se puede usar todos los días en lugar del Explorador para copiar.

Hecho el 29/12/2026, y probado en un Windows 11 virtual:

- **La ventana** ✔ (`fiuw.exe`, 0,8 MB), con todo lo de la lista. También acepta archivos pegados con Ctrl+V y desde «Enviar a». Lo que se suelta mientras copia queda en cola.
- **Un disco que se va a media copia** ✔. La ventana espera, y sigue sola cuando vuelve.
- **Cerrar o apagar a media copia** ✔. Pregunta antes de cerrar, frena el apagado mientras copia y ofrece la copia la próxima vez. El aviso de apagado de Windows se simuló: falta apagar un equipo de verdad.
- **El instalador** ✔, por usuario y sin permisos de administrador.
- **Archivos chicos tres veces más rápidos** ✔. El antivirus de Windows revisa cada archivo cuando alguien lo abre para leerlo. Fiu ya no suelta los archivos de hasta 1 MiB hasta que tienen su nombre final: de 6,3 a 1,9 ms cada uno.
- **Cuántos archivos a la vez** ✔. Ocho entre discos que no pierden tiempo saltando de un archivo a otro (SSD internos), y uno en los demás. Los de 16 MiB o más, de a dos: más no fue más rápido, y todos quedarían por la mitad en un corte.

De paso apareció un error, ya corregido: si se iba un disco exFAT de **origen**, Fiu creía que alguien había borrado los archivos y daba la copia por terminada.

También el 29/12/2026, sobre la segunda maqueta:

- **Los botones** son planos y de ángulos rectos, y se iluminan al pasar por encima.
- **Doble clic en la ventana** muestra los archivos en curso con su avance, los últimos en llegar y los que fallaron, con su motivo.
- **Reintentar** uno o todos. Mientras copia, queda anotado para el final.
- **Posponer** suelta los discos y la memoria, y deja la copia en pendientes. Si había otra en cola, empieza. **Detener** borra lo que quedó por la mitad.
- **Se cierra sola** a los 4 segundos de terminar, solo si todo salió bien y no queda nada pendiente. Con un problema, una pregunta o alguien usándola, se queda. Se apaga en el menú.
- **Quitar de la lista** ✔ (en la 0.0.14, [maqueta aprobada](https://claude.ai/artifact/Y3KJhdojYsKw84eUnyRWkA) el 30/12/2026). El motor ya lo hace ✔: se quita un archivo o una carpeta con la copia en marcha, también el que va por la mitad, y se puede devolver. Lo devuelto después de su turno se copia al final, sin preguntar por lo que ya había llegado. Queda en el diario en el acto, así que se respeta después de un corte. Nunca borra un original ni algo que ya llegó; al mover, lo quitado se queda en su lugar. En la ventana, «Archivos» muestra la lista: se busca por nombre, se abren carpetas, se eligen varios con Ctrl, Shift o el teclado, y se quitan con la ✕ o con Supr. Las carpetas se leen solo al abrirlas, así que no cuesta nada tenerla cerrada, y muestra hasta 20 000 elementos por carpeta: el resto se busca por nombre.
- **La cola a la vista** ✔ (en la 0.0.15, aprobada en la misma maqueta). A la misma unidad se espera, a otra se empieza de una vez, cada copia con sus botones en la misma ventana. Cuenta el disco donde se escribe: dos letras del mismo disco son una sola unidad, y en la red, la carpeta compartida. «Empezar ya» se salta la espera. De lo que espera se puede ver la lista y quitar archivos antes de que empiece. Se abre una lista a la vez, para que la ventana no se salga de la pantalla. Falta probar con dos discos de verdad.
- **Los programas dicen de quién son** (en la 0.0.16). Defender marcó Fiu en la PC de Rolo como `Bearfoos.A!ml`, una alarma de su modelo automático. A `fiu.exe` y a `fiu_shell.dll` les faltaban todos los datos (nombre, titular, versión), y a los demás, algunos. El armado falla si falta alguno. Con eSign alcanzó, pero no es una garantía: la solución de fondo es la firma.
- **Un borde fino** alrededor, para que no se pierda sobre un fondo del mismo color. Es semitransparente y se puede quitar. Lo dibuja Fiu, porque el de Windows 11 no se ve en todas las computadoras.
- **Colores:** claro, oscuro, como Windows u OLED con negro sólido, y ocho colores de acento. En cada tema se oscurecen o aclaran lo justo para que se vean.

Falta: usarla unos días en una PC de verdad.

#### El Explorador

Rolo pidió que Fiu haga las copias de Windows «lo más transparente posible», como TeraCopy.

Windows arma un menú cada vez que alguien suelta o pega archivos en una carpeta. Con el botón derecho lo muestra. Con el izquierdo, o al pegar, ejecuta la opción predeterminada sin mostrar nada. Una extensión puede agregar opciones a ese menú (`DragDropHandlers`), y Fiu agrega la suya y la pone como predeterminada solo cuando Windows iba a **copiar**. No reemplaza ni modifica nada de Windows.

- **Lo que sigue siendo de Windows:** mover dentro de un mismo disco, los accesos directos, duplicar en la misma carpeta, los destinos que piden administrador, lo que no tiene ruta propia (teléfonos, archivos dentro de un ZIP) y lo que otro programa dejó en la carpeta temporal, porque puede borrarlo enseguida.
- **La extensión vive dentro del Explorador**, así que hace lo mínimo: anota qué copiar y abre `fiuw.exe`. Un error suyo no sale de ella, y si Fiu no se puede abrir, copia Windows.
- **La ventana no aparece** si la copia tarda menos de 0,7 s y no hay nada que preguntar. Si aparece, se cierra sola a los 2,5 s de terminar bien, salvo que se haya apagado esa opción.
- **Se elige** en el instalador y en el menú de Fiu. Después de la 1.0.0 la casilla viene desmarcada, salvo que ya se hubiera elegido. Una instalación silenciosa no lo activa.
- **Lo que se pierde:** Ctrl+Z en el Explorador no deshace una copia hecha por Fiu.

Probado el 29/12/2026 en un Windows 11 virtual, contando quién hizo cada copia:

- **Las hace Fiu** ✔: arrastrar a otro disco, Ctrl+V, el menú del botón derecho, el escritorio, 2000 archivos juntos y otra pegada mientras copiaba 3 GB.
- **Las hace Windows** ✔: duplicar, una carpeta sin permiso, un archivo de un ZIP, con la opción apagada y con `fiuw.exe` dañado a propósito.
- **El instalador** ✔ actualiza y desinstala aunque el Explorador tenga cargada la extensión, y recuerda si se desmarcó la opción.

Desde la 0.0.9, **una actualización vale en el acto**. El Explorador nunca suelta la extensión que cargó, así que cada versión lleva nombre y número propios, y toma la nueva sin reiniciar. Antes seguía con la vieja: quien venía de una versión sin «mover» veía que cortar y pegar lo hacía Windows.

**Con TeraCopy 4 instalado**, su propio panel aparece antes, en cada pegada, y pregunta quién copia. Si se elige «Explorer», copia o mueve Fiu.

Falta: usarla unos días.

### 6. Mover

Es la única función que borra originales, así que llega cuando el motor ya tiene uso real.

- En el mismo disco, cambiar el nombre.
- Entre discos: copiar, comprobar, asegurar en disco, revisar que el original no cambió y recién ahí borrarlo.

**Se cierra cuando** cortar en cualquier paso deja siempre al menos una copia completa. ✔ 29/12/2026, en NTFS y exFAT.

Hecho el 29/12/2026, y probado en un Windows 11 virtual:

- **En el mismo disco** ✔ solo cambian los nombres: es inmediato y no se copia nada. Si la carpeta ya existe, se juntan, y por cada archivo repetido se pregunta.
- **Entre discos** ✔ siempre se comprueba, aunque la opción esté apagada. Los originales se borran al final y solo si **todo** llegó: con un archivo que falle, no se borra ninguno.
- **Antes de borrar cada uno** ✔ se abren a la vez el original y su copia, sin dejar que nadie los cambie, y se confirma que los dos siguen como cuando se compararon. Si algo no coincide, el original queda y Fiu lo dice.
- **Lo omitido, los accesos especiales y lo que cambió** ✔ quedan donde estaban, y las carpetas se borran solo si quedaron vacías.
- **Flujos de NTFS** ✔. Si el destino no los admite, el original que los tiene no se borra. La marca que dejan los navegadores en las descargas no cuenta.
- **Cortes** ✔. Una prueba mata el proceso en cada paso de una movida, en NTFS y en exFAT, y revisa que cada archivo esté entero en alguno de los dos lados. Después la retoma hasta el final.
- **En la ventana** ✔: «Mover» al lado de «Copiar», soltar con Shift, o pegar con Ctrl+V algo que se cortó. Vale una sola vez: la siguiente vuelve a ser una copia. También está `fiu move`.

- **En el Explorador** ✔, entre discos distintos: cortar y pegar, arrastrar con Shift y «Mover con Fiu» en el menú del botón derecho. Dentro del mismo disco, o si borrar los originales pide administrador, mueve Windows.

El riesgo propio del Explorador era que borrara los originales por su cuenta, creyendo que ya se habían movido. Se probó cambiando `fiuw.exe` por un programa que no hace nada: con las dos formas de mover, con archivos y con carpetas, los originales quedaron en su lugar. Con `fiuw.exe` dañado o la opción apagada, mueve Windows.

### 7. Salir a la calle

- Revisión del repositorio antes de hacerlo público ✔ 30/12/2026: sin claves, correos ni rutas personales en ningún commit.
- La [web](https://fiu.centeran.com/), en español e inglés.
- **La 1.0.0** es la 0.0.16 y muestra cuánto va bajando lo que viene de la nube. Defender marcó un armado suyo como `Wacatac.H!ml`, aunque ya tenía los datos completos. Desde entonces el instalador va sin comprimir, para que un antivirus vea los programas tal cual son. Ese armado se instaló en la PC de Rolo sin alarma ✔ 30/12/2026. Cada versión se juzga de nuevo: la solución de fondo es la firma.
- Después: versión portable, firma de código y Microsoft Store.

#### Publicar una versión

1. Subir el número en `Cargo.toml` y `Cargo.lock`, por pull request.
2. Con eso ya en `main`: `git tag v1.2.3` y `git push origin v1.2.3`. La etiqueta va antes que la versión de GitHub: si se crea desde la página, ya existe y el flujo falla.
3. El [flujo](../.github/workflows/release.yml) corre todas las pruebas, firma el origen del instalador que salió de ellas y deja un borrador con su `SHA256SUMS.txt`.
4. Escribir qué hay de nuevo y publicar el borrador.

El registro de origen dice de qué código y de qué corrida salió el instalador. No reemplaza la firma de código: SmartScreen y Defender no lo miran.

#### Por mejorar

Sale de una revisión del código del 30/12/2026.

- **Un corte de luz de verdad.** Las 21 caídas fueron pantallas azules en una máquina virtual: se pierde lo que Windows tenía en memoria, pero no lo que el disco tenía en la suya. Falta cortar la corriente de un disco externo con alimentación propia, y la de una PC, en NTFS y en exFAT: mientras copia, justo al terminar y mientras borra los originales. Se cierra cuando, después de cada corte, cada archivo está entero en alguno de los dos lados.
- **La firma de código.** La de Microsoft (Artifact Signing) acepta a personas solo de Estados Unidos y Canadá. [SignPath Foundation](https://signpath.org) no cobra a proyectos de código abierto, pero hay que postularse y en la firma figuran ellos como editor. Falta decidir.
- **Al retomar no se relee de más** ✔ (1.1.1). Casi todo lo descargado lleva una nota aparte (`Zone.Identifier`), y por ella se volvía a leer entero lo que ya estaba confirmado. Ahora solo se comprueba la nota. Además, no importa si otro programa está usando ese archivo.
- **La segunda comprobación, a la vista** ✔ (1.1.1). Al mover entre discos, antes de borrar cada original se vuelven a leer los dos. La ventana decía «Borrando los originales» sin avanzar. Ahora esa parte cuenta desde el principio en el porcentaje, la línea y el tiempo que falta, y cada archivo grande muestra por dónde va.
- **Partir los archivos más grandes.** `app.rs` y `view.rs` rondan las 1800 líneas, y `file.rs` las 1600. Conviene separarlos de a uno, en cambios que solo muevan código. Antes tiene que entrar lo que esté abierto, para no chocar.
- **Los nombres.** `hear`, `Said` o `Left` se leen bien en su lugar, pero cuesta buscarlos y saber qué son desde afuera. Al partir cada archivo es buen momento para revisarlos.

### 8. Lo que otros hacen y Fiu todavía no

Pedido por Rolo el 01/01/2027, después de comparar Fiu con TeraCopy. El orden va de lo que menos puede poner en riesgo un archivo a lo que más. Ninguna cambia cómo se copia hoy si no se pide.

1. **Archivos de sumas de comprobación.** Formato decidido: SHA-256, como lo escribe `sha256sum`, que también leen Linux, macOS y TeraCopy. Va en tres partes:
   - **Línea de comandos, hecha.** `fiu sums` escribe la lista de una carpeta o un archivo, y `fiu check` comprueba una carpeta contra una lista. Solo leen, y del disco, no de la memoria de Windows. Una lista puede venir de cualquiera: ninguna ruta suya se abre, se busca entre lo que hay en la carpeta. Así una lista no puede hacer que la PC se conecte a otra ni que lea fuera de la carpeta. Los enlaces no se siguen.
   - **Guardar la lista al copiar, hecha.** `fiu copy --sums` y `fiu move --sums`. La suma sale de la misma lectura del origen, sin dejar de comprobar con BLAKE3, y queda en el diario: una copia hecha en varias veces no vuelve a leer nada. La lista se escribe recién cuando no falta nada, porque una incompleta se vería igual que una completa. Al mover, se escribe antes de borrar el primer original, y si no se puede escribir, no se borra ninguno. En un i5-13600H, un hilo suma unos 1.700 MB/s con SHA-256 y unos 3.400 con BLAKE3; sin las instrucciones propias del procesador, SHA-256 baja a unos 320 MB/s. Por eso, en los archivos grandes, la suma va en un hilo aparte mientras se escribe. En la VM (Ryzen 9 9900X, disco virtual, 8 archivos a la vez, seis vueltas intercaladas), 4.000 archivos de 100 KB tardan lo mismo con lista o sin ella (2,6 s), y 4,8 GB en tres archivos pasan de unos 6,5 s a unos 6,9 s, menos de lo que varía una vuelta de otra. Lo que sí sube es el trabajo del procesador en los archivos grandes: de 3,4 a 5,7 s en total.
   - **La ventana, hecha** ([maqueta aprobada](https://claude.ai/artifact/A1bGuSFyPbbiSVWB43kxte) el 01/01/2027). En el menú: dejar una lista con cada copia (apagado hasta que la persona lo pida), comprobar una carpeta con su lista, y hacer la lista de una carpeta. Si se suelta una lista sobre Fiu, pregunta si comprobar sus archivos o copiarla. Al comprobar, la ventana no se cierra sola: quien pregunta quiere leer la respuesta. La lista lleva el nombre de lo que se copió (`Videos.sha256`), y lo que haya alrededor de esa carpeta no se nombra. Fiu aparece en «Abrir con» para los `.sha256`, sin cambiar con qué se abren al hacer doble clic.
2. **Varios destinos a la vez.** El origen se lee una vez y cada destino se comprueba por su cuenta. Si uno falla o se desconecta, los demás siguen, y ese se puede retomar solo. Al mover, los originales se van únicamente cuando **todos** los destinos están enteros. El registro hoy tiene un solo destino por copia: hay que ampliarlo sin dejar de leer los anteriores.
3. **Archivos en uso.** Con una instantánea de Windows (VSS), que necesita permisos de administrador. La ventana no va a correr con ellos: los pide un ayudante aparte, y solo cuando la persona lo elige. Sin pedirlo, todo sigue como ahora: el archivo no se copia y se dice cuál es. Hay que avisar que la copia es de ese instante. No sirve para mover, porque el original sigue en uso.
4. **Linux** ([#49](https://github.com/reiterstahl/fiu/issues/49)). La meta, dicha en público, es una primera versión experimental en febrero de 2027, solo con la línea de comandos. Va en este orden:
   1. **Separar** en el motor lo común de lo propio de Windows, sin cambiar cómo funciona hoy. Sirven tal cual las listas SHA-256, la pausa, el avance y los informes. Lo que toca el disco, no: escribir, asegurar lo escrito, renombrar sin pisar nada, reconocer un disco, y conservar permisos, fechas y enlaces.
   2. **Copiar y comprobar**, leyendo del disco y no de la memoria, sin pisar lo que ya existe.
   3. **Retomar** después de un corte, con un banco de pruebas propio: discos que fallan, que se desconectan y que se arrastran.
   4. **Publicar la experimental**, con el visto bueno de Rolo.
   5. **Mover**, recién después: es lo único que borra originales.

   Lo difícil: en Linux, un disco que deja de responder puede trabar una lectura sin que el programa la pueda cancelar. Posponer y dejar un archivo de lado necesitan otro diseño, y quizá no queden igual de bien. La ventana es solo de Windows y sería otro proyecto.
5. **macOS.** El motor habla directo con Windows, y también la ventana. Antes de empezar hay que ver qué se puede compartir, y cómo se comprueba ahí que lo escrito llegó al disco. Necesita su propio banco de pruebas.

## Límites hasta acá

- Con `--verify none`, un corte de luz justo después de copiar puede perder datos que Windows todavía no había escrito.
- Aun comprobando, queda la memoria interna del propio disco. Fiu le pide que guarde todo antes de releer, pero no puede confirmar que lo haya hecho.
- Un apagón o un cierre forzado puede dejar un temporal `.fiu-….tmp` junto al destino. Se borra al retomar esa copia, y no estorba si no se retoma.
- Al posponer, el espacio de lo que ya llegó sigue ocupado en el destino, en un temporal `.fiu-….tmp`. Se borra al quitar la copia de pendientes, si el disco está conectado.
- En la red, Windows no permite pedirle al servidor que asegure los nombres de una carpeta. El contenido de cada archivo sí se manda y se vuelve a leer, pero no se puede saber si el servidor contestó desde su memoria.
- NTFS permite guardar datos adicionales dentro de un archivo («flujos»). Se copian y se comparan. exFAT y FAT32 no los admiten, y Windows los descarta sin avisar. Al mover, Fiu conserva el original y lo explica. Al copiar, dice al final cuántos archivos los tenían, y la ventana no se cierra sola. Al retomar, vuelve a revisar los flujos del origen y cuenta también los que faltan en archivos ya confirmados.
- Al mover entre discos, los permisos propios de cada archivo no viajan: toma los de la carpeta de destino. Los atributos extendidos, que casi nadie usa, no se revisan.
- Al mover dentro de un disco exFAT, un corte de luz en el instante exacto del cambio de nombre tiene el mismo riesgo que al reemplazar.
- Las carpetas que faltan en el destino se crean, y quedan aunque la copia falle.
- Si se desconecta el disco de origen a mitad de un archivo grande, ese archivo empieza de nuevo al volver: Windows borra lo que llevaba. Si se desconecta el de destino, sigue desde donde quedó. Medido el 30/12/2026; por mejorar.
- Al reemplazar en exFAT, un corte de luz en el instante exacto del cambio de nombre puede dejar el disco sin ninguno de los dos nombres. NTFS lleva un registro que lo evita; exFAT, no.
- Las copias que esperan en la cola se anotan al cerrar la ventana o al apagar. Si se corta la luz, solo se recuerda la que estaba en marcha.
- Un teléfono conectado por USB (MTP) no se puede usar con Fiu: no es un disco, no tiene rutas ni permite asegurar lo escrito. Esa copia la hace Windows, como siempre. Su tarjeta de memoria en un lector sí funciona.
- Un lector de pantalla solo se entera del estado por el título de la ventana. Los botones se usan con el teclado, pero no se anuncian.

## Qué cambió respecto de la primera idea

| Primera idea | Plan | Por qué |
|---|---|---|
| La durabilidad ante cortes queda para después | Fase 2 | Es la obsesión del proyecto |
| Mover va antes que la interfaz | La ventana va antes | Mover es lo más riesgoso y conviene que llegue con el motor ya usado |
| La comprobación viene apagada | Viene encendida | Lo decidió Rolo el 29/12/2026 |
| Calcular BLAKE3 al leer queda para el final | Fase 2 | Con la comprobación encendida, su costo se paga siempre |
| Nombre provisional `copia` | `fiu` | Ya tiene nombre |

## Lo que apareció al revisar la primera idea

Los marcados con ✔ se comprobaron en Windows Server el 29/12/2026, y `crates/lab` vuelve a comprobar en cada corrida casi todos. Los marcados con ⚠ son hipótesis por probar.

1. **«Verificado» puede no decir nada del disco.** Si la copia se relee enseguida, Windows puede contestar desde su memoria. Se evita vaciando a disco y releyendo con `FILE_FLAG_NO_BUFFERING`. Queda un límite: la memoria interna del propio disco, que Windows no controla del todo. ✔ Resuelto en la fase 2.
2. **Había un hueco entre comprobar y publicar.** ✔ Se cierra abriendo el temporal una sola vez, sin permitir escrituras ajenas, y usando ese mismo acceso para leerlo y para darle su nombre final. Nadie más pudo escribirlo, borrarlo ni renombrarlo, y si el nombre ya existe, Windows rechaza el cambio y ese archivo queda intacto. Funciona en NTFS y en exFAT.
3. **Los archivos de solo lectura complican la limpieza.** ✔ `CopyFile2` conserva ese atributo. En NTFS, `FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE` los borra en un paso; exFAT lo rechaza y hay que quitarles el atributo antes.
4. **La fecha de creación y los permisos no se copian.** ✔ `CopyFile2` conserva la fecha de modificación, pero no la de creación: la pone Fiu. Los permisos, según la documentación, tampoco pasan al archivo nuevo.
5. **OneDrive.** Los archivos que están solo en la nube usan el mismo mecanismo que los enlaces, que Fiu rechaza. Escritorio y Documentos suelen vivir ahí. Hay que ver qué recibe Fiu y evitar tanto rechazarlos sin explicación como descargar cientos de GB sin avisar. ✔ Resuelto en la 0.0.11: Fiu los reconoce, dice cuánto falta descargar, y la descarga se puede detener enseguida. Se comprobó con una nube de mentira que usa el mecanismo de Windows y, el 30/12/2026, con un OneDrive de verdad. Ahí se vio que la ventana parecía detenida mientras bajaba: desde la 1.0.0 «faltan X» y la línea avanzan con lo que llega, y una luz se mueve aunque OneDrive no diga cuánto va.
6. **En exFAT, la identidad de un archivo cambia al renombrarlo.** ✔ Ni siquiera existe la de 128 bits (`FILE_ID_INFO`), solo la antigua. Aguanta desconectar el disco, pero no el renombrado con el que Fiu publica cada archivo. Retomar en esos discos necesita otra forma de reconocerlos.
7. **Un archivo que otro programa está escribiendo no se copia.** Es a propósito, pero tiene que explicarse bien: «está en uso», y cuál es.
8. **El menú corto de Windows 11** pide que el programa tenga identidad de paquete, y eso lleva a la firma de código. ⚠
9. **Windows puede seguir nombrando la letra de un disco que ya no está.** ✔ Y después dársela a otro. Por eso Fiu tiene que preguntar por el volumen, nunca por la letra.

## Antes de la primera versión pública

Chatcito revisó el código el 29/12/2026 y pidió reforzar cinco cosas:

| Qué | Cómo está |
|---|---|
| Comprobar los flujos alternativos de NTFS | ✔ Se vuelven a leer y se comparan. Al mover, si el destino no los admite, el original queda. Al copiar, se dice cuántos archivos llegaron sin ellos |
| Recuperación en USB, exFAT y SMB | ✔ En discos virtuales y con una carpeta de red de la misma computadora. Con un SSD por USB, en una PC de verdad, se copiaron 165 GB por vuelta ✔ 30/12/2026. Falta con otra computadora |
| Que lo guardado sobreviva a un apagón | ✔ En una máquina virtual, tirando abajo Windows entero (ver «Apagones»). Falta en una PC de verdad, con un disco de verdad |
| Pruebas largas de cancelar y retomar | Hay una al azar (`soak.rs`): 679 rondas con 1334 cortes por la mitad en 12 minutos, sin perder nada ✔ 29/12/2026. Dejada una hora y media con la 0.0.11: 7473 rondas y más de 13 000 cortes sin perder ni dañar nada, hasta que una última copia quedó sin terminar, el 30/12/2026. No se pudo repetir: coincidió con otro programa mirando ese disco. Falta saber qué archivo fue: la prueba ahora lo dice. Con la 0.0.12, 2775 rondas en 40 minutos, y con la 0.0.13, 1527 rondas y 3425 cortes en 27 minutos, sin fallas. Las dos se cortaron antes de tiempo. La última, porque el escritorio de Windows guarda algo de cada disco que llega: tras unas 620 desconexiones ocupaba 3 GB, y ya se había cerrado solo tres veces ese día. No tenía cargado nada de Fiu. La prueba ahora desconecta 400 veces como máximo, y a veces junta varios archivos grandes. El 30/12/2026, la 0.0.13 hizo 6394 rondas en 97 minutos y falló en la siguiente, sin perder nada: un archivo grande dio «no se encuentra» y hubo que reintentarlo. **Era un error de Fiu**, corregido en la 0.0.16: al retomar, los temporales volvían a contar desde cero, y un archivo podía recibir el nombre que otro todavía iba a buscar. Es probable que lo de la 0.0.11 fuera lo mismo. Hay una prueba que lo provoca siempre. **La 0.0.16 hizo dos horas enteras, hasta el final: 9067 rondas y 7314 cortes antes de que la copia terminara, sin fallas** ✔ 30/12/2026. Los 13 000 de la 0.0.11 y los 3425 de la 0.0.13 son intentos: incluyen los que llegaron con la copia ya terminada. En esta fueron 15 648. El 31/12/2026, con lo que después sería la 1.1.1, falló a los 4 minutos y medio, sin perder nada: al desconectar un disco exFAT justo al terminar de mover, la carpeta de origen reapareció vacía. **Era un error de Fiu**, que ya estaba en la 1.0.0 y la 1.1.0: no aseguraba en el disco de origen lo que acababa de borrar. Corregido en el PR #34, con una prueba que lo provoca siempre leyendo el disco por debajo de Windows. **Repetida con el arreglo, hizo las dos horas enteras: 10 521 rondas, 266 813 archivos (630 GB) y 11 525 cortes antes de que la copia terminara, sin fallas** ✔ 31/12/2026. **Con el código de la 1.1.2, otras dos horas enteras: 12 739 rondas, 322 223 archivos (757 GB) y 10 728 cortes, sin fallas** ✔ 1/1/2027 Con la 1.1.3, el 1/1/2027: 9505 rondas, 240 425 archivos, 561 GB y 11 574 cortes en dos horas, sin fallas ✔ |
| Comparación con FastCopy, TeraCopy y Robocopy | ✔ En una máquina virtual, con `tools\measure.ps1`. Falta en una PC de verdad |

### Apagones

Se hizo caer un Windows virtual entero, con una pantalla azul provocada, mientras Fiu copiaba o movía 3003 archivos. Fueron 21 caídas, en NTFS y en exFAT: a la mitad, mientras borraba los originales y justo al terminar. **No se perdió ni se dañó ningún archivo**, y lo que quedó pendiente se retomó hasta el final ✔ 29/12/2026.

La copia que se cortó justo al terminar, en exFAT, mostró un error de Fiu: 7 archivos quedaron con el nombre temporal y sin registro para retomarlos. Los originales estaban intactos. La causa: **en exFAT, pedirle a Windows que guarde una carpeta contesta que sí y no escribe los nombres**. Los escribe si se guarda la raíz del disco o cualquier archivo. En NTFS alcanza con la carpeta.

- **Copiar** ✔ desde la 0.0.10: antes de dar la copia por terminada, Fiu guarda también la raíz.
- **Mover** ✔ no estuvo expuesto: ya guardaba la raíz antes de borrar el primer original.
- **La prueba** ✔ (`names.rs`), en exFAT, NTFS y FAT32, lee el disco por debajo del sistema de archivos, apenas termina la copia. Desenchufar un disco virtual no sirve para esto, porque Windows escribe lo pendiente antes de soltarlo. Sin el arreglo falla: faltan 8 nombres de 40.
- **Las caídas no alcanzan para probarlo**: después del hallazgo, dos más con la 0.0.9, justo al terminar, salieron bien. Depende de un instante, y por eso hace falta la prueba que lee el disco.

## Pruebas y costos

Mientras el repositorio fue privado, GitHub cobraba los minutos. Público no los cobra, pero la costumbre queda:

- las pruebas de Windows corren en los pull requests, no en cada cambio;
- los archivos que dejan las corridas se borran a los 7 días;
- las mediciones de velocidad no salen de ahí: un equipo compartido no da tiempos confiables.

Los discos, la red y las colecciones reales no se usan sin permiso para cada prueba.

## Decidido

Por Rolo, el 29/12/2026:

- **El código va en inglés.** Los documentos de trabajo, en español.
- **La comprobación viene encendida.** Se puede apagar.
- **Fiu puede reemplazar un archivo existente, o guardar el nuevo con otro nombre,** solo si la persona lo elige.
- **La colección tiene discos exFAT y NTFS,** así que las pruebas cubren los dos desde la fase 0.

## Por decidir

| Pregunta | Hace falta para |
|---|---|
| ¿Con qué carpeta de otra computadora se prueba la red? | Fase 4 |
