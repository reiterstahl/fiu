//! Everything the window says, in Spanish and in English, and how it writes numbers.

use std::sync::atomic::{AtomicBool, Ordering};

static SPANISH: AtomicBool = AtomicBool::new(true);

pub fn speak_spanish(yes: bool) {
    SPANISH.store(yes, Ordering::Relaxed);
}

fn is_spanish() -> bool {
    SPANISH.load(Ordering::Relaxed)
}

fn say<T>(spanish: T, english: T) -> T {
    if is_spanish() { spanish } else { english }
}

macro_rules! phrases {
    ($($name:ident: $spanish:literal, $english:literal;)*) => {
        $(pub fn $name() -> &'static str { say($spanish, $english) })*
    };
}

phrases! {
    drop_here: "Arrastrá archivos o carpetas hasta acá", "Drag files or folders here";
    or_paste: "O copialos en el Explorador y pegalos con Ctrl+V", "Or copy them in Explorer and paste them with Ctrl+V";
    where_to: "¿Dónde dejo la copia?", "Where should the copy go?";
    copy_here: "Copiar acá", "Copy here";
    where_to_move: "¿A dónde lo muevo?", "Where should it go?";
    move_here: "Mover acá", "Move here";
    to_copy: "Copiar", "Copy";
    to_move: "Mover", "Move";
    originals_go_last: "Los originales se borran al final, si todo llegó bien", "The originals are deleted at the end, if everything arrived well";
    moving: "Moviendo", "Moving";
    checking_again: "Comprobando de nuevo", "Checking again";
    goes_if_same: "Cada original se borra si su copia sigue igual", "Each original goes only if its copy still matches";
    moved: "Movido", "Moved";
    moved_and_checked: "Movido, y está entero", "Moved, and it is all there";
    checked_before: "Cada copia se comprobó antes de borrar su original", "Every copy was checked before deleting its original";
    same_drive: "Es el mismo disco: no hizo falta copiar nada", "It is the same drive: there was nothing to copy";
    originals_stay: "No se borró ningún original", "No original was deleted";
    some_originals_stay: "Lo que llegó, queda. Faltan originales por borrar", "What arrived stays. Some originals are still there";
    in_line: "En cola", "In line";
    start_now: "Empezar ya", "Start now";
    leave_queue: "Quitar de la cola", "Take out of the line";
    keep_going: "Seguir", "Go on";
    take_up: "Retomar", "Resume";
    take_up_all: "Retomar todas", "Resume all";
    copy_something_else: "Copiar otra cosa", "Copy something else";
    postpone: "Posponer", "Postpone";
    postponed: "Pospuesta", "Postponed";
    postponing: "Soltando los discos", "Letting the drives go";
    goes_on_from_there: "Sigue donde quedó", "It goes on from there";
    unplug_them: "Fiu soltó los discos: ya los podés desconectar", "Fiu let the drives go: you can unplug them now";
    forget: "Quitar de pendientes", "Remove from pending";
    forget_question: "¿Quitarla? El archivo que quedó por la mitad se borra", "Remove it? The file left halfway is deleted";
    forget_it: "Quitar", "Remove";
    no: "No", "No";
    safe_whenever: "Lo que ya llegó está a salvo. Seguí cuando quieras.", "What already arrived is safe. Go on whenever you want.";
    no_drive: "Falta el disco", "The drive is not here";
    cut_short: "Se cortó de golpe. Sigue donde quedó.", "It was cut short. It goes on from there.";
    looks: "Apariencia…", "Appearance…";
    theme: "Tema", "Theme";
    color: "Color", "Color";
    ready: "Listo", "Done";
    edge: "Borde", "Edge";
    thin_edge: "Fino", "Thin";
    no_edge: "Sin borde", "None";
    as_windows: "Como Windows", "Like Windows";
    light: "Claro", "Light";
    dark: "Oscuro", "Dark";
    ember: "Brasa", "Ember";
    tangerine: "Mandarina", "Tangerine";
    lightning: "Relámpago", "Lightning";
    mint: "Menta", "Mint";
    sky: "Cielo", "Sky";
    grape: "Uva", "Grape";
    bubblegum: "Chicle", "Bubblegum";
    frost: "Escarcha", "Frost";
    files_button: "Archivos", "Files";
    search_list: "Buscar en la lista", "Search the list";
    take_out: "Quitar de la copia", "Take out of the copy";
    take_out_moving: "Quitar, y dejarlo donde está", "Take out, and leave it where it is";
    put_back: "Devolver", "Put back";
    not_copied: "No se copia", "Not copied";
    not_moved: "No se mueve", "Not moved";
    clear_search: "Borrar la búsqueda", "Clear the search";
    searching: "Buscando", "Searching";
    reading_folder: "Leyendo la carpeta", "Reading the folder";
    cannot_read: "No se pudo leer esta carpeta", "This folder could not be read";
    empty_folder: "Está vacía", "It is empty";
    nothing_found: "Nada con ese nombre", "Nothing with that name";
    more_by_name: "Hay más. Buscalos por nombre.", "There are more. Search for them by name.";
    latest: "Últimos copiados", "Latest files";
    active_waiting: "En espera", "Waiting";
    active_recovering: "Comprobando lo que ya había", "Checking what was there";
    active_downloading: "Descargando de la nube", "Downloading from the cloud";
    active_copying: "Copiando", "Copying";
    active_settling: "Terminando de escribir", "Finishing writing";
    active_checking: "Comprobando", "Checking";
    active_halfway: "Por la mitad", "Halfway";
    at_the_end: "Se reintenta al terminar", "It will be tried again at the end";
    getting_ready: "Preparando la copia", "Getting ready";
    counting: "Contando archivos", "Counting files";
    finishing: "Terminando", "Finishing";
    paused: "En pausa", "Paused";
    safe_so_far: "Lo que ya llegó está a salvo", "What already arrived is safe";
    waiting: "Esperando el disco", "Waiting for the drive";
    settling: "Terminando de escribir en el disco", "Finishing writing to the drive";
    not_answering: "El disco no responde", "The drive is not answering";
    until_it_is_back: "Esperando a que vuelva", "Waiting for it to come back";
    stopped_answering: "el disco dejó de responder: lo que falta queda para después", "the drive stopped answering: the rest is left for later";
    plug_it: "Conectá el disco y sigue solo, aunque cambie de letra", "Plug the drive in and it goes on by itself, even with another letter";
    done: "Listo, y está entero", "Done, and it is all there";
    done_unchecked: "Listo", "Done";
    each_checked: "Cada archivo se volvió a leer y es igual al original", "Every file was read back and matches the original";
    not_checked: "Copiado sin comprobar, como pediste", "Copied without checking, as you asked";
    stopped: "Copia detenida", "Copy stopped";
    what_arrived_stays: "Lo que ya llegó, queda", "What already arrived stays";
    with_problems: "Terminó, con problemas", "Finished, with problems";
    stop_question: "¿Detener del todo?", "Stop for good?";
    close_question: "Todavía está copiando", "It is still copying";
    postpone_and_close: "Posponer y cerrar", "Postpone and close";
    keep_copying: "Seguir copiando", "Keep copying";
    skip: "Omitir", "Skip";
    replace: "Reemplazar", "Replace";
    keep_both: "Conservar los dos", "Keep both";
    arrives: "Llega", "Arriving";
    is_there: "Ya está", "Already there";
    newest: "Más reciente", "Newer";
    largest: "Más grande", "Larger";
    new_one_stays: "Queda el que llega. El que ya está se pierde.", "The new one stays. The one already there is lost.";
    old_one_stays: "Queda el que ya está. El que llega no se copia.", "The one already there stays. The new one is not copied.";
    nobody_moves: "Queda el que ya está. El que llega sigue en su lugar.", "The one already there stays. The new one stays where it was.";
    keep_both_menu: "Al conservar los dos", "When keeping both";
    example: "archivo.jpg", "file.jpg";
    today: "hoy", "today";
    yesterday: "ayer", "yesterday";
    same_for_all: "Igual con los que siguen", "The same for the rest";
    retry: "Reintentar", "Try again";
    retry_all: "Reintentar todos", "Try all again";
    copy_list: "Copiar la lista", "Copy the list";
    already_running: "Esa copia ya está en marcha en otra ventana.", "That copy is already running in another window.";
    broke: "Algo falló adentro de Fiu. Lo que ya llegó, queda.", "Something broke inside Fiu. What already arrived stays.";
    choose_files: "Elegir archivos", "Choose files";
    choose_folder: "Elegir carpeta", "Choose a folder";
    verify_menu: "Comprobar las copias", "Check the copies";
    leave_menu: "Cerrar al terminar, si todo salió bien", "Close when done, if everything went well";
    sums_menu: "Dejar una lista de sumas (SHA-256)", "Leave a list of checksums (SHA-256)";
    check_menu: "Comprobar una carpeta con su lista…", "Check a folder against its list…";
    make_menu: "Hacer la lista de una carpeta…", "Make the list of a folder…";
    which_list: "¿Con qué lista compruebo?", "Which list should it check against?";
    lists: "Listas de sumas", "Lists of checksums";
    all_files: "Todos los archivos", "All files";
    check_it: "Comprobar", "Check";
    which_folder: "¿Dónde están los archivos de esa lista?", "Where are the files of that list?";
    list_which: "¿De qué carpeta hago la lista?", "Which folder should the list be about?";
    make_it: "Hacer la lista", "Make the list";
    check_files: "Comprobar los archivos", "Check the files";
    copy_offered: "Copiar la lista a otro lado", "Copy the list somewhere else";
    cancel: "Cancelar", "Cancel";
    looking_at_list: "Leyendo la lista", "Reading the list";
    check_now: "Comprobar ahora", "Check now";
    check_again: "Comprobar de nuevo", "Check again";
    copy_names: "Copiar los nombres", "Copy the names";
    making_list: "Haciendo la lista", "Making the list";
    stopping_it: "Fiu no cambió nada", "Fiu changed nothing";
    same_as_before: "Todo sigue igual", "Nothing has changed";
    stopped_list: "No terminó la lista", "The list was not finished";
    check_stopped: "Comprobación detenida", "Check stopped";
    could_not_check: "No se pudo comprobar", "It could not be checked";
    could_not_list: "No se pudo hacer la lista", "The list could not be made";
    not_finished: "No se pudo terminar", "It could not be finished";
    drive_left: "El disco se desconectó o dejó de responder", "The drive was unplugged or stopped answering";
    no_list: "No quedó ninguna lista", "No list was left";
    a_folder: "Carpeta", "Folder";
    strange_line: "La lista tiene algo que no se entiende", "The list has something that makes no sense";
    reading_question: "Todavía está leyendo", "It is still reading";
    explorer_menu: "Copiar y mover con Fiu en el Explorador", "Copy and move with Fiu in Explorer";
    lost_list: "Fiu no pudo leer qué había que copiar. No se copió nada: volvé a pegarlo.", "Fiu could not read what to copy. Nothing was copied: paste it again.";
    shutdown: "Fiu está copiando. Si apagás ahora, sigue la próxima vez donde quedó.", "Fiu is copying. If you shut down now, it will go on from there next time.";
    no_window: "Windows no pudo crear la ventana de Fiu.", "Windows could not create the Fiu window.";
    minimize: "Minimizar", "Minimize";
    close: "Cerrar", "Close";
    menu: "Opciones", "Options";
    pause: "Pausar", "Pause";
    stop: "Detener", "Stop";
    open_folder: "Abrir la carpeta", "Open the folder";
}

/// `1 234 567`, or with commas in English.
pub fn count(number: u64) -> String {
    let digits = number.to_string();
    let mut text = String::new();
    for (i, digit) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            text.push(say('\u{a0}', ','));
        }
        text.push(digit);
    }
    text
}

fn decimal(number: f64, places: usize) -> String {
    let text = format!("{number:.places$}");
    if is_spanish() { text.replace('.', ",") } else { text }
}

const UNITS: [(f64, &str); 5] = [(1e12, "TB"), (1e9, "GB"), (1e6, "MB"), (1e3, "KB"), (1.0, "B")];

fn unit(bytes: u64) -> (f64, &'static str) {
    *UNITS.iter().find(|(size, _)| bytes as f64 >= *size).unwrap_or(&UNITS[4])
}

fn in_unit(bytes: u64, (size, _): (f64, &str)) -> String {
    let number = bytes as f64 / size;
    decimal(number, usize::from(size > 1e6 && number < 100.0))
}

pub fn size(bytes: u64) -> String {
    let unit = unit(bytes);
    format!("{} {}", in_unit(bytes, unit), unit.1)
}

/// The same, to compare two of them: small numbers have a decimal.
pub fn fine_size(bytes: u64) -> String {
    let (size, name) = unit(bytes);
    let number = bytes as f64 / size;
    let places = usize::from(size >= 1e6 && number < 100.0 || size >= 1e3 && number < 10.0);
    format!("{} {name}", decimal(number, places))
}

pub fn checking(bytes_per_second: f64) -> String {
    let speed = speed(bytes_per_second);
    say(format!("Comprobando a {speed}"), format!("Checking at {speed}"))
}

pub fn copied(part: u64, whole: u64) -> String {
    format!("{} {}", part_of(part, whole), say("copiados", "copied"))
}

/// While it comes from the cloud, before it can be copied.
pub fn downloaded(part: u64, whole: u64) -> String {
    format!("{} {}", part_of(part, whole), say("descargados", "downloaded"))
}

/// Both in the unit of the second one: `126 de 300 GB`.
pub fn part_of(part: u64, whole: u64) -> String {
    let unit = unit(whole);
    format!("{} {} {} {}", in_unit(part, unit), say("de", "of"), in_unit(whole, unit), unit.1)
}

pub fn speed(bytes_per_second: f64) -> String {
    format!("{}/s", size(bytes_per_second.max(0.0) as u64))
}

/// Files or folders.
pub fn some_items(number: u64) -> String {
    let noun = if number == 1 { say("elemento", "item") } else { say("elementos", "items") };
    format!("{} {noun}", count(number))
}

pub fn files(done: u64, found: u64) -> String {
    let noun = if found == 1 { say("archivo", "file") } else { say("archivos", "files") };
    format!("{} {} {} {noun}", count(done), say("de", "of"), count(found))
}

pub fn left(seconds: f64) -> String {
    let seconds = seconds.round().max(1.0) as u64;
    let (number, unit) = match seconds {
        0..90 => (seconds, "s"),
        90..5400 => ((seconds + 30) / 60, "min"),
        _ => ((seconds + 1800) / 3600, "h"),
    };
    match (is_spanish(), number) {
        (true, 1) => format!("Queda 1 {unit}"),
        (true, _) => format!("Quedan {number} {unit}"),
        (false, _) => format!("{number} {unit} left"),
    }
}

/// How much of it is still only in the cloud.
pub fn left_to_download(bytes: u64) -> String {
    say(format!("Faltan {}", size(bytes)), format!("{} left", size(bytes)))
}

#[cfg(windows)]
pub fn doing(doing: fiu_core::copy::Doing) -> &'static str {
    use fiu_core::copy::Doing;
    match doing {
        Doing::Waiting => active_waiting(),
        Doing::Downloading => active_downloading(),
        Doing::Recovering => active_recovering(),
        Doing::Copying => active_copying(),
        Doing::Settling => active_settling(),
        Doing::Checking => active_checking(),
        Doing::CheckingAgain => checking_again(),
    }
}

/// `Quitar 3`, for the chosen ones.
pub fn take_out_some(count: usize) -> String {
    say(format!("Quitar {count}"), format!("Take out {count}"))
}

pub fn taken_out(count: usize) -> String {
    let count = self::count(count as u64);
    match (is_spanish(), count.as_str()) {
        (true, "1") => "1 quitado".into(),
        (true, _) => format!("{count} quitados"),
        (false, _) => format!("{count} taken out"),
    }
}

/// What was taken out, once the copy is over.
pub fn stayed_out(count: usize) -> String {
    let items = some_items(count as u64);
    match (is_spanish(), count) {
        (true, 1) => format!("Quitaste {items} de la copia, y sigue en su lugar"),
        (true, _) => format!("Quitaste {items} de la copia, y siguen en su lugar"),
        (false, 1) => format!("You took {items} out of the copy, and it is still in its place"),
        (false, _) => format!("You took {items} out of the copy, and they are still in place"),
    }
}

/// What is inside a folder: `12 de 40 archivos, 3 GB`.
pub fn inside(arrived: u64, files: u64, bytes: u64) -> String {
    let size = size(bytes);
    if arrived == 0 {
        let noun = if files == 1 { say("archivo", "file") } else { say("archivos", "files") };
        format!("{} {noun}, {size}", count(files))
    } else {
        format!("{}, {size}", self::files(arrived, files))
    }
}

/// How a selection is called: by its name, or by how many there are.
pub fn items(count: usize, from: &str) -> String {
    match (is_spanish(), from.is_empty()) {
        (true, true) => format!("{count} elementos"),
        (true, false) => format!("{count} elementos de {from}"),
        (false, true) => format!("{count} items"),
        (false, false) => format!("{count} items from {from}"),
    }
}

pub fn queued(count: usize) -> String {
    say(format!("{count} en cola"), format!("{count} in line"))
}

/// What is done to that one.
pub fn checking_that(name: &str) -> String {
    say(format!("Comprobando {name}"), format!("Checking {name}"))
}

pub fn listing_that(name: &str) -> String {
    say(format!("Haciendo la lista de {name}"), format!("Making the list of {name}"))
}

/// The same, while it waits.
pub fn check_that(name: &str) -> String {
    say(format!("Comprobar {name}"), format!("Check {name}"))
}

pub fn list_that(name: &str) -> String {
    say(format!("Hacer la lista de {name}"), format!("Make the list of {name}"))
}

pub fn read(part: u64, whole: u64) -> String {
    format!("{} {}", part_of(part, whole), say("leídos", "read"))
}

pub fn all_read(bytes: u64) -> String {
    format!("{} {}", size(bytes), say("leídos", "read"))
}

pub fn is_a_list(name: &str) -> String {
    say(format!("{name} es una lista de sumas"), format!("{name} is a list of checksums"))
}

pub fn about_list(files: u64, is_there: bool) -> String {
    let count = self::count(files);
    let noun = if files == 1 { say("archivo", "file") } else { say("archivos", "files") };
    let (spanish, english) = match (is_there, files) {
        (true, 1) => {
            ("Está en la misma carpeta que la lista.", "It is in the same folder as the list.")
        }
        (true, _) => {
            ("Están en la misma carpeta que la lista.", "They are in the same folder as the list.")
        }
        (false, 1) => ("No está al lado de la lista.", "It is not next to the list."),
        (false, _) => ("No están al lado de la lista.", "They are not next to the list."),
    };
    say(format!("Tiene {count} {noun}. {spanish}"), format!("It has {count} {noun}. {english}"))
}

/// `left_out` are the ones with a name that cannot be written.
pub fn left_list(name: &str, left_out: u64) -> String {
    let words = say(
        format!("Dejó la lista de sumas en {name}"),
        format!("It left the checksums in {name}"),
    );
    match left_out {
        0 => words,
        1 => format!("{words}, {}", say("menos 1 archivo", "without 1 file")),
        _ => {
            let count = count(left_out);
            format!(
                "{words}, {}",
                say(format!("menos {count} archivos"), format!("without {count} files"))
            )
        }
    }
}

pub fn made_list(name: &str) -> String {
    say(format!("La lista quedó en {name}"), format!("The list is in {name}"))
}

/// Every file that the list names is the same. `extras` are not named there.
pub fn all_the_same(files: u64, extras: u64) -> String {
    let count = self::count(files);
    let same = match (is_spanish(), files) {
        (true, 1) => "El archivo es el de la lista".into(),
        (true, _) => format!("Los {count} archivos son los de la lista"),
        (false, 1) => "The file is the one in the list".into(),
        (false, _) => format!("The {count} files are the ones in the list"),
    };
    if extras == 0 { same } else { format!("{same}. {}", others(extras)) }
}

pub fn others(extras: u64) -> String {
    let count = self::count(extras);
    say(
        format!("Además hay {count} que la lista no nombra"),
        format!("There {} {count} more not in the list", if extras == 1 { "is" } else { "are" }),
    )
}

pub fn still_the_same(good: u64, files: u64) -> String {
    let all = self::files(good, files);
    match (is_spanish(), files) {
        (true, 1) => format!("{all} sigue igual"),
        (true, _) => format!("{all} siguen iguales"),
        (false, _) => format!("{all} still the same"),
    }
}

pub fn not_as_listed(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 no está como en la lista".into(),
        (true, _) => format!("{} no están como en la lista", self::count(count)),
        (false, 1) => "1 is not as listed".into(),
        (false, _) => format!("{} are not as listed", self::count(count)),
    }
}

pub fn not_in_list(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 no está en la lista".into(),
        (true, _) => format!("{} no están en la lista", self::count(count)),
        (false, 1) => "1 is not in the list".into(),
        (false, _) => format!("{} are not in the list", self::count(count)),
    }
}

pub fn strange_lines(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 línea no se entiende".into(),
        (true, _) => format!("{} líneas no se entienden", self::count(count)),
        (false, 1) => "1 line makes no sense".into(),
        (false, _) => format!("{} lines make no sense", self::count(count)),
    }
}

/// When not all of them are copies.
pub fn things_at_once(count: usize) -> String {
    say(format!("{count} tareas a la vez"), format!("{count} tasks at once"))
}

/// Of copies, when there is more than one.
pub fn at_once(count: usize) -> String {
    say(format!("{count} copias a la vez"), format!("{count} copies at once"))
}

pub fn waits_for(name: &str) -> String {
    say(format!("Espera a {name}"), format!("Waits for {name}"))
}

pub fn exists(name: &str) -> String {
    say(format!("«{name}» ya existe"), format!("“{name}” already exists"))
}

/// How long, in the biggest unit that says something.
fn time(seconds: u64) -> String {
    const DAY: u64 = 86_400;
    let units = [
        (365 * DAY, 1, ("año", "años"), ("year", "years")),
        (30 * DAY, 2, ("mes", "meses"), ("month", "months")),
        (DAY, 1, ("día", "días"), ("day", "days")),
        (3600, 1, ("hora", "horas"), ("hour", "hours")),
        (60, 1, ("minuto", "minutos"), ("minute", "minutes")),
        (1, 0, ("segundo", "segundos"), ("second", "seconds")),
    ];
    let fits = units.iter().find(|(unit, least, ..)| seconds / unit >= *least);
    let &(unit, _, spanish, english) = fits.unwrap_or(&units[5]);
    let number = seconds / unit;
    let (one, many) = say(spanish, english);
    format!("{number} {}", if number == 1 { one } else { many })
}

/// The one that arrives against the one that is there: whether it is newer, or older, and for how
/// many seconds, and whether it is bigger, or smaller, and for how many bytes. `dated` is whether
/// both dates are known.
pub fn difference(age: Option<(bool, u64)>, weight: Option<(bool, u64)>, dated: bool) -> String {
    let same = age.map(|it| it.0) == weight.map(|it| it.0);
    let age = age.map(|(newer, seconds)| match (time(seconds), newer) {
        (time, true) => say(format!("es {time} más reciente"), format!("is {time} newer")),
        (time, false) => say(format!("es {time} más antiguo"), format!("is {time} older")),
    });
    let weight = weight.map(|(bigger, bytes)| match (fine_size(bytes), bigger) {
        (size, true) => say(format!("pesa {size} más"), format!("is {size} bigger")),
        (size, false) => say(format!("pesa {size} menos"), format!("is {size} smaller")),
    });
    match (age, weight) {
        (Some(age), Some(weight)) => {
            let and = if same { say("y", "and") } else { say(", pero", ", but") };
            let gap = if same { " " } else { "" };
            say(
                format!("El que llega {age}{gap}{and} {weight}."),
                format!("The new one {age}{gap}{and} {weight}."),
            )
        }
        (Some(age), None) => say(
            format!("Pesan lo mismo, pero el que llega {age}."),
            format!("They are the same size, but the new one {age}."),
        ),
        (None, Some(weight)) if dated => say(
            format!("Tienen la misma fecha, pero el que llega {weight}."),
            format!("They have the same date, but the new one {weight}."),
        ),
        (None, Some(weight)) => {
            say(format!("El que llega {weight}."), format!("The new one {weight}."))
        }
        (None, None) if dated => say(
            "Tienen la misma fecha y el mismo tamaño. Parecen el mismo archivo.".into(),
            "They have the same date and size. They look like the same file.".into(),
        ),
        (None, None) => say("Pesan lo mismo.".into(), "They are the same size.".into()),
    }
}

/// What happens if both stay. `None` if its name is not known yet.
pub fn both_stay(name: Option<&str>) -> String {
    match name {
        Some(name) => say(
            format!("Conservar los dos: el que llega se guarda como «{name}»."),
            format!("Keep both: the new one is saved as “{name}”."),
        ),
        None => say(
            "Conservar los dos: el que llega se guarda con otro nombre.".into(),
            "Keep both: the new one is saved with another name.".into(),
        ),
    }
}

/// Files that the person chose not to copy.
pub fn skipped(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 archivo quedó como estaba, como pediste".into(),
        (true, _) => format!("{} archivos quedaron como estaban, como pediste", self::count(count)),
        (false, 1) => "1 file was left as it was, as you asked".into(),
        (false, _) => format!("{} files were left as they were, as you asked", self::count(count)),
    }
}

/// Files that had something else inside, besides their content.
pub fn stripped(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "Ese disco no guarda los datos adicionales de 1 archivo".into(),
        (true, _) => {
            format!("Ese disco no guarda los datos adicionales de {} archivos", self::count(count))
        }
        (false, 1) => "That drive cannot keep the additional data of 1 file".into(),
        (false, _) => {
            format!("That drive cannot keep the additional data of {} files", self::count(count))
        }
    }
}

/// When moving, not everything that went wrong was a copy.
pub fn problems_moving(count: u64) -> String {
    let noun = if count == 1 { say("archivo", "file") } else { say("archivos", "files") };
    let count = self::count(count);
    say(format!("{count} {noun} con problemas"), format!("{count} {noun} with problems"))
}

pub fn problems(count: u64) -> String {
    match (is_spanish(), count) {
        (true, 1) => "No se pudo copiar 1 archivo".into(),
        (true, _) => format!("No se pudieron copiar {} archivos", self::count(count)),
        (false, 1) => "1 file could not be copied".into(),
        (false, _) => format!("{} files could not be copied", self::count(count)),
    }
}

/// The same next to the number of files, where there is less room.
pub fn with_trouble(count: u64) -> String {
    let count = self::count(count);
    say(format!("{count} con problemas"), format!("{count} with problems"))
}

pub fn pending(count: usize) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 pendiente".into(),
        (true, _) => format!("{count} pendientes"),
        (false, _) => format!("{count} pending"),
    }
}

pub fn pending_copies(count: usize) -> String {
    match (is_spanish(), count) {
        (true, 1) => "1 copia pendiente".into(),
        (true, _) => format!("{count} copias pendientes"),
        (false, 1) => "1 pending copy".into(),
        (false, _) => format!("{count} pending copies"),
    }
}

pub fn postponed_ago(seconds: u64) -> String {
    say(format!("La pospusiste {}.", ago(seconds)), format!("Postponed {}.", ago(seconds)))
}

pub fn ago(seconds: u64) -> String {
    let (number, unit) = match seconds {
        0..4 => return say("recién", "just now").into(),
        4..60 => (seconds, "s"),
        60..3600 => (seconds / 60, "min"),
        3600..86_400 => (seconds / 3600, "h"),
        86_400..172_800 => (1, say("día", "day")),
        _ => (seconds / 86_400, say("días", "days")),
    };
    say(format!("hace {number} {unit}"), format!("{number} {unit} ago"))
}

pub fn and_more(count: u64) -> String {
    say(format!("Y {} más", self::count(count)), format!("And {} more", self::count(count)))
}

pub fn drive(letter: &str) -> String {
    say(format!("Disco {letter}"), format!("Drive {letter}"))
}

pub fn about() -> String {
    format!("Fiu {}", env!("CARGO_PKG_VERSION"))
}

#[cfg(windows)]
pub mod trouble {
    //! Why something was not copied.

    use super::say;
    use fiu_core::copy::audit::Wrong;
    use fiu_core::copy::{Rejection, Stage, Stay, Trouble};
    use std::io::ErrorKind;
    use std::time::{Duration, SystemTime};

    pub fn rejection(reason: Rejection) -> &'static str {
        match reason {
            Rejection::SourceMissing => say("ya no está ahí", "it is not there anymore"),
            Rejection::SourceIsLink => say(
                "es un enlace, y Fiu no los sigue",
                "it is a link, and Fiu does not follow them",
            ),
            Rejection::DestinationIsFolder => {
                say("ya hay una carpeta con ese nombre", "there is a folder with that name")
            }
            Rejection::DestinationIsFile => {
                say("ya hay un archivo con ese nombre", "there is a file with that name")
            }
            Rejection::DestinationIsLink => say(
                "ahí hay un enlace, y Fiu no los sigue",
                "there is a link there, and Fiu does not follow them",
            ),
            Rejection::Overlap => say(
                "es el mismo lugar, o quedaría dentro de sí misma",
                "it is the same place, or it would end up inside itself",
            ),
            Rejection::SameFile => say("es el mismo archivo", "it is the same file"),
            Rejection::BadName => say("ese nombre no es válido", "that name is not valid"),
            Rejection::TooBigForDrive => say(
                "el disco usa FAT32, que no admite archivos de 4 GB o más",
                "the drive uses FAT32, which does not hold files of 4 GB or more",
            ),
        }
    }

    pub fn stage(stage: Stage) -> &'static str {
        match stage {
            Stage::Listing => say("no se pudo leer la carpeta", "the folder could not be read"),
            Stage::OpeningSource => say("no se pudo abrir", "it could not be opened"),
            Stage::CheckingDestination => {
                say("no se pudo usar el destino", "the destination could not be used")
            }
            Stage::Downloading => say(
                "está solo en la nube y no se pudo descargar",
                "it is only in the cloud, and it could not be downloaded",
            ),
            Stage::Copying => say("falló la copia", "copying failed"),
            Stage::Flushing => {
                say("no se pudo guardar en el disco", "it could not be saved to the drive")
            }
            Stage::Comparing => say("falló la comprobación", "checking failed"),
            Stage::Publishing => {
                say("no se le pudo dar su nombre", "it could not be given its name")
            }
            Stage::WritingList => say(
                "no se pudo escribir la lista de sumas",
                "the list of sums could not be written",
            ),
            Stage::Moving => say("no se pudo mover", "it could not be moved"),
            Stage::Removing => say(
                "la copia llegó, pero no se pudo borrar el original",
                "the copy arrived, but the original could not be deleted",
            ),
            Stage::FinishingFolder => {
                say("no se pudieron poner las fechas", "the dates could not be set")
            }
        }
    }

    pub fn why(trouble: &Trouble) -> String {
        match trouble {
            Trouble::Exists => say("ya existe", "it already exists").into(),
            Trouble::Unsuitable(reason) => rejection(*reason).into(),
            // Windows explains its own errors in the language of the person.
            Trouble::Failed { stage: Stage::Downloading, error } => {
                let why = known(error).map_or_else(|| system(error), Into::into);
                format!("{}: {why}", stage(Stage::Downloading))
            }
            Trouble::Failed { stage, error } => match known(error) {
                Some(reason) => reason.into(),
                None => format!("{}. {}", self::stage(*stage), system(error)),
            },
            Trouble::Stays(Stay::Changed) => say(
                "la copia llegó, pero algo cambió mientras tanto: el original se queda",
                "the copy arrived, but something changed in the meantime: the original stays",
            )
            .into(),
            Trouble::Stays(Stay::HasMore) => say(
                "la copia llegó, pero ese disco no guarda sus datos adicionales: el original se queda",
                "the copy arrived, but that drive cannot keep its additional data: the original stays",
            )
            .into(),
            Trouble::Leftover(error) => format!(
                "{}. {}",
                say("quedó un temporal sin borrar", "a temporary file could not be deleted"),
                system(error)
            ),
        }
    }

    /// Why a file is not as its list says, or is not in it.
    pub fn wrong(wrong: &Wrong) -> String {
        let words = match wrong {
            Wrong::Changed => say("El contenido cambió", "The content changed"),
            Wrong::Missing => say("Falta", "It is missing"),
            Wrong::Link => say(
                "Es un enlace, y Fiu no los sigue",
                "It is a link, and Fiu does not follow them",
            ),
            Wrong::Name => say("Su nombre no se puede escribir", "Its name cannot be written"),
            Wrong::Unread(error) if fiu_core::copy::is_damaged(error) => {
                say("El disco no lo pudo leer", "The drive could not read it")
            }
            Wrong::Unread(error) if fiu_core::copy::is_silent(error) => {
                say("El disco no respondió", "The drive did not answer")
            }
            Wrong::Unread(error) => {
                let why = known(error).map_or_else(|| system(error), Into::into);
                let mut letters = why.chars();
                let first = letters.next().map(|it| it.to_uppercase().to_string());
                return first.unwrap_or_default() + letters.as_str();
            }
        };
        words.into()
    }

    /// Why a folder could not be checked, or listed.
    pub fn audit(error: &std::io::Error, checks: bool) -> String {
        let words = match error.kind() {
            ErrorKind::InvalidData if checks => say(
                "Ese archivo no es una lista de sumas SHA-256",
                "That file is not a list of SHA-256 sums",
            ),
            ErrorKind::FileTooLarge => {
                say("Es demasiado grande para ser una lista", "It is too big to be a list")
            }
            ErrorKind::NotFound if checks => say(
                "La lista o la carpeta ya no están ahí",
                "The list or the folder is not there anymore",
            ),
            ErrorKind::NotFound => say("Ahí no hay archivos", "There are no files there"),
            ErrorKind::PermissionDenied => {
                say("No tenés permiso en esa carpeta", "You do not have permission in that folder")
            }
            _ => return system(error),
        };
        words.into()
    }

    /// The usual reasons, in a few words.
    fn known(error: &std::io::Error) -> Option<&'static str> {
        const ACCESS_DENIED: i32 = 5;
        const SHARING_VIOLATION: i32 = 32;
        const LOCK_VIOLATION: i32 = 33;
        const HANDLE_DISK_FULL: i32 = 39;
        const DISK_FULL: i32 = 112;
        if fiu_core::copy::is_silent(error) {
            return Some(say(
                "el disco no respondió: Fiu lo dejó de lado y siguió",
                "the drive did not answer: Fiu left it aside and went on",
            ));
        }
        if fiu_core::copy::is_damaged(error) {
            return Some(say(
                "el disco falló ahí: puede tener sectores dañados",
                "the drive failed there: it may have damaged sectors",
            ));
        }
        Some(match error.raw_os_error()? {
            SHARING_VIOLATION | LOCK_VIOLATION => {
                say("otro programa lo está usando", "another program is using it")
            }
            ACCESS_DENIED => say("no tenés permiso", "you do not have permission"),
            DISK_FULL | HANDLE_DISK_FULL => {
                say("no queda espacio en el disco", "there is no space left on the drive")
            }
            _ => return None,
        })
    }

    /// When something happened, as this person writes it: the date, or that it was today, and the time.
    pub fn moment(time: SystemTime) -> Option<(String, String)> {
        use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
        use windows::Win32::Globalization::{
            DATE_SHORTDATE, GetDateFormatEx, GetTimeFormatEx, TIME_NOSECONDS,
        };
        use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};
        use windows::core::PCWSTR;
        /// From 1601 to 1970.
        const BEFORE: u64 = 11_644_473_600;
        let here = |time: SystemTime| {
            let since = time.duration_since(std::time::UNIX_EPOCH).ok()?;
            let ticks = (since.as_secs() + BEFORE) * 10_000_000;
            let (low, high) = (ticks as u32, (ticks >> 32) as u32);
            let file = FILETIME { dwLowDateTime: low, dwHighDateTime: high };
            let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
            // SAFETY: every pointer is to a value that lives through the call.
            unsafe {
                FileTimeToSystemTime(&file, &mut utc).ok()?;
                SystemTimeToTzSpecificLocalTime(None, &utc, &mut local).ok()?;
            }
            Some(local)
        };
        let local = here(time)?;
        let (mut date, mut hour) = ([0_u16; 80], [0_u16; 80]);
        // SAFETY: every pointer is to a value that lives through the call, and the slices know
        // their length.
        let lengths = unsafe {
            let none = PCWSTR::null();
            [
                GetDateFormatEx(none, DATE_SHORTDATE, Some(&local), none, Some(&mut date), none),
                GetTimeFormatEx(none, TIME_NOSECONDS, Some(&local), none, Some(&mut hour)),
            ]
        };
        let text = |wide: &[u16], length: i32| {
            String::from_utf16_lossy(&wide[..(length.max(1) - 1) as usize])
        };
        let is_that_day = |back: u64| {
            let day = SystemTime::now().checked_sub(Duration::from_secs(back * 86_400));
            day.and_then(here).is_some_and(|day| {
                (day.wYear, day.wMonth, day.wDay) == (local.wYear, local.wMonth, local.wDay)
            })
        };
        let date = match (is_that_day(0), is_that_day(1)) {
            (true, _) => super::today().to_owned(),
            (_, true) => super::yesterday().to_owned(),
            _ => text(&date, lengths[0]),
        };
        Some((date, text(&hour, lengths[1])))
    }

    /// Without the number that the standard library adds at the end.
    pub fn system(error: &std::io::Error) -> String {
        if error.kind() == std::io::ErrorKind::InvalidData {
            return say(
                "La copia no es igual al original.",
                "The copy does not match the original.",
            )
            .into();
        }
        let text = error.to_string();
        text.split(" (os error").next().unwrap_or(&text).to_owned()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// All in one test: the language is the same for the whole program.
    #[test]
    fn numbers_read_well_in_both_languages() {
        speak_spanish(true);
        assert_eq!(count(1_234_567), "1\u{a0}234\u{a0}567");
        assert_eq!(size(38_200_000_000), "38,2 GB");
        assert_eq!(size(300_000_000_000), "300 GB");
        assert_eq!(size(512), "512 B");
        assert_eq!(
            [900, 1200, 640_000, 4_800_000, 158_000_000].map(fine_size),
            ["900 B", "1,2 KB", "640 KB", "4,8 MB", "158 MB"]
        );
        assert_eq!(part_of(126_000_000_000, 300_000_000_000), "126 de 300 GB");
        assert_eq!(part_of(0, 0), "0 de 0 B");
        assert_eq!(speed(1.8e9), "1,8 GB/s");
        assert_eq!(files(1, 1), "1 de 1 archivo");
        assert_eq!(
            (left(0.2), left(89.0), left(90.0)),
            ("Queda 1 s".into(), "Quedan 89 s".into(), "Quedan 2 min".into())
        );
        assert_eq!(left(7200.0), "Quedan 2 h");
        for (seconds, words) in [
            (3, "3 segundos"),
            (119, "1 minuto"),
            (3600 * 47, "1 día"),
            (86_400 * 46, "46 días"),
            (86_400 * 60, "2 meses"),
            (86_400 * 800, "2 años"),
        ] {
            assert_eq!(time(seconds), words);
        }
        let say = |age, weight| difference(age, weight, true);
        assert_eq!(
            say(Some((true, 86_400 * 46)), Some((true, 1_700_000))),
            "El que llega es 46 días más reciente y pesa 1,7 MB más."
        );
        assert_eq!(
            say(Some((true, 10_800)), Some((false, 212_000))),
            "El que llega es 3 horas más reciente, pero pesa 212 KB menos."
        );
        assert_eq!(
            say(Some((false, 60)), None),
            "Pesan lo mismo, pero el que llega es 1 minuto más antiguo."
        );
        assert_eq!(
            say(None, Some((true, 5))),
            "Tienen la misma fecha, pero el que llega pesa 5 B más."
        );
        assert_eq!(difference(None, None, false), "Pesan lo mismo.");
        speak_spanish(false);
        assert_eq!(count(1_234_567), "1,234,567");
        assert_eq!(size(38_200_000_000), "38.2 GB");
        assert_eq!(left(1.0), "1 s left");
        speak_spanish(true);
    }
}
