//! Lock-wall wording. The service only sends codes; the UI picks the language
//! from the child's Windows UI language (Russian, Spanish, otherwise English).

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Lang {
    En,
    Ru,
    Es,
}

pub fn detect() -> Lang {
    let id = unsafe { windows_sys::Win32::Globalization::GetUserDefaultUILanguage() } & 0x3ff;
    match id {
        0x19 | 0x22 | 0x23 => Lang::Ru, // Russian, Ukrainian, Belarusian
        0x0a => Lang::Es,
        _ => Lang::En,
    }
}

pub struct Texts {
    pub title: String,
    pub detail: String,
}

pub fn lock_texts(lang: Lang, reason: &str, opens_at: Option<&str>, code_enabled: bool) -> Texts {
    let (title, detail): (&str, String) = match (lang, reason) {
        (Lang::Ru, "manual") => ("Родитель заблокировал компьютер", String::new()),
        (Lang::Es, "manual") => ("Tus padres han bloqueado el ordenador", String::new()),
        (_, "manual") => ("Your parent has locked the computer", String::new()),

        (Lang::Ru, "hours") => ("Сейчас не время для компьютера", opens_at.map(|t| format!("Откроется в {t}.")).unwrap_or("До завтра!".into())),
        (Lang::Es, "hours") => ("Ahora no es hora de usar el ordenador", opens_at.map(|t| format!("Se desbloquea a las {t}.")).unwrap_or("¡Hasta mañana!".into())),
        (_, "hours") => ("It is not computer time now", opens_at.map(|t| format!("It unlocks at {t}.")).unwrap_or("See you tomorrow!".into())),

        (Lang::Ru, "limit") => ("Время на сегодня закончилось", "До завтра!".into()),
        (Lang::Es, "limit") => ("Se acabó tu tiempo de hoy", "¡Hasta mañana!".into()),
        (_, "limit") => ("Your time for today is up", "See you tomorrow!".into()),

        (Lang::Ru, "offline") => ("Нет связи с сервером родителя", "Компьютер откроется, когда связь вернётся.".into()),
        (Lang::Es, "offline") => ("Sin conexión con el servidor de tus padres", "Se desbloqueará cuando vuelva la conexión.".into()),
        (_, "offline") => ("No connection to your parent's server", "It unlocks when the connection is back.".into()),

        (Lang::Ru, "unpaired") => ("Компьютер не привязан к панели родителя", "Попроси родителя привязать его заново.".into()),
        (Lang::Es, "unpaired") => ("Este ordenador no está vinculado al panel", "Pide a tus padres que lo vinculen de nuevo.".into()),
        (_, "unpaired") => ("This computer is not linked to your parent's panel", "Ask your parent to pair it again.".into()),

        (Lang::Ru, _) => ("Компьютер заблокирован", String::new()),
        (Lang::Es, _) => ("El ordenador está bloqueado", String::new()),
        (_, _) => ("The computer is locked", String::new()),
    };
    let mut detail = detail;
    if code_enabled && matches!(reason, "manual" | "hours" | "limit" | "offline" | "unpaired") {
        let hint = match lang {
            Lang::Ru => "Родитель может открыть компьютер кодом.",
            Lang::Es => "Tus padres pueden desbloquearlo con un código.",
            Lang::En => "Your parent can unlock it with a code.",
        };
        detail = if detail.is_empty() { hint.to_string() } else { format!("{detail} {hint}") };
    }
    Texts { title: title.to_string(), detail }
}

pub fn label(lang: Lang, key: &str) -> &'static str {
    match (lang, key) {
        (Lang::Ru, "code") => "Код родителя",
        (Lang::Es, "code") => "Código de padres",
        (_, "code") => "Parent's code",
        (Lang::Ru, "unlock") => "Открыть",
        (Lang::Es, "unlock") => "Desbloquear",
        (_, "unlock") => "Unlock",
        (Lang::Ru, "retry") => "Повторить",
        (Lang::Es, "retry") => "Reintentar",
        (_, "retry") => "Try again",
        (Lang::Ru, "shutdown") => "Выключить",
        (Lang::Es, "shutdown") => "Apagar",
        (_, "shutdown") => "Shut down",
        (Lang::Ru, "confirm") => "Точно выключить?",
        (Lang::Es, "confirm") => "¿Apagar de verdad?",
        (_, "confirm") => "Really shut down?",
        (Lang::Ru, "checking") => "Проверяю код…",
        (Lang::Es, "checking") => "Comprobando el código…",
        (_, "checking") => "Checking the code…",
        (Lang::Ru, "wrong") => "Неверный код.",
        (Lang::Es, "wrong") => "Código incorrecto.",
        (_, "wrong") => "Wrong code.",
        (Lang::Ru, "not_configured") => "Коды ещё не настроены.",
        (Lang::Es, "not_configured") => "Los códigos aún no están configurados.",
        (_, "not_configured") => "Codes are not set up yet.",
        (Lang::Ru, "too_short") => "Введите код.",
        (Lang::Es, "too_short") => "Escribe el código.",
        (_, "too_short") => "Enter the code.",
        (Lang::Ru, "no_service") => "Нет связи со службой.",
        (Lang::Es, "no_service") => "Sin conexión con el servicio.",
        (_, "no_service") => "No connection to the service.",
        _ => "",
    }
}

pub fn durations(lang: Lang) -> [(&'static str, u32); 4] {
    match lang {
        Lang::Ru => [("30 мин", 30), ("1 час", 60), ("2 часа", 120), ("4 часа", 240)],
        Lang::Es => [("30 min", 30), ("1 hora", 60), ("2 horas", 120), ("4 horas", 240)],
        Lang::En => [("30 min", 30), ("1 hour", 60), ("2 hours", 120), ("4 hours", 240)],
    }
}

pub fn lockout(lang: Lang, sec: u64) -> String {
    let (n, unit) = if sec >= 120 { (sec.div_ceil(60), "m") } else { (sec, "s") };
    match (lang, unit) {
        (Lang::Ru, "m") => format!("Слишком много попыток. Подождите {n} мин."),
        (Lang::Ru, _) => format!("Слишком много попыток. Подождите {n} с."),
        (Lang::Es, "m") => format!("Demasiados intentos. Espera {n} min."),
        (Lang::Es, _) => format!("Demasiados intentos. Espera {n} s."),
        (_, "m") => format!("Too many attempts. Wait {n} min."),
        (_, _) => format!("Too many attempts. Wait {n} s."),
    }
}

pub fn granted(lang: Lang, minutes: u32) -> String {
    match lang {
        Lang::Ru => format!("Открыто на {minutes} мин."),
        Lang::Es => format!("Desbloqueado {minutes} min."),
        Lang::En => format!("Unlocked for {minutes} min."),
    }
}

pub fn warn(lang: Lang, minutes: u32) -> String {
    match lang {
        Lang::Ru => format!("До блокировки осталось {minutes} мин."),
        Lang::Es => format!("Quedan {minutes} min antes del bloqueo."),
        Lang::En => format!("{minutes} min left before the lock."),
    }
}
