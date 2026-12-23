//! The macOS menu bar. Tauri's default menu is English only, so it is rebuilt with the
//! app language using the standard macOS item titles.

use tauri::{
    menu::{AboutMetadata, Menu, PredefinedMenuItem, Submenu},
    AppHandle,
};

use crate::{error::AppResult, i18n};

struct Labels {
    about: &'static str,
    services: &'static str,
    hide: &'static str,
    hide_others: &'static str,
    show_all: &'static str,
    quit: &'static str,
    edit: &'static str,
    undo: &'static str,
    redo: &'static str,
    cut: &'static str,
    copy: &'static str,
    paste: &'static str,
    select_all: &'static str,
    window: &'static str,
    minimize: &'static str,
    zoom: &'static str,
    close_window: &'static str,
}

const EN: Labels = Labels {
    about: "About {app}",
    services: "Services",
    hide: "Hide {app}",
    hide_others: "Hide Others",
    show_all: "Show All",
    quit: "Quit {app}",
    edit: "Edit",
    undo: "Undo",
    redo: "Redo",
    cut: "Cut",
    copy: "Copy",
    paste: "Paste",
    select_all: "Select All",
    window: "Window",
    minimize: "Minimize",
    zoom: "Zoom",
    close_window: "Close Window",
};

const ZH_CN: Labels = Labels {
    about: "关于 {app}",
    services: "服务",
    hide: "隐藏 {app}",
    hide_others: "隐藏其他",
    show_all: "全部显示",
    quit: "退出 {app}",
    edit: "编辑",
    undo: "撤销",
    redo: "重做",
    cut: "剪切",
    copy: "拷贝",
    paste: "粘贴",
    select_all: "全选",
    window: "窗口",
    minimize: "最小化",
    zoom: "缩放",
    close_window: "关闭窗口",
};

const JA: Labels = Labels {
    about: "{app}について",
    services: "サービス",
    hide: "{app}を非表示",
    hide_others: "ほかを非表示",
    show_all: "すべてを表示",
    quit: "{app}を終了",
    edit: "編集",
    undo: "取り消す",
    redo: "やり直す",
    cut: "カット",
    copy: "コピー",
    paste: "ペースト",
    select_all: "すべてを選択",
    window: "ウインドウ",
    minimize: "しまう",
    zoom: "拡大/縮小",
    close_window: "ウインドウを閉じる",
};

const KO: Labels = Labels {
    about: "{app}에 관하여",
    services: "서비스",
    hide: "{app} 가리기",
    hide_others: "기타 가리기",
    show_all: "모두 보기",
    quit: "{app} 종료",
    edit: "편집",
    undo: "실행 취소",
    redo: "실행 복귀",
    cut: "오려두기",
    copy: "복사하기",
    paste: "붙여넣기",
    select_all: "전체 선택",
    window: "윈도우",
    minimize: "최소화",
    zoom: "확대/축소",
    close_window: "윈도우 닫기",
};

const ZH_TW: Labels = Labels {
    about: "關於 {app}",
    services: "服務",
    hide: "隱藏 {app}",
    hide_others: "隱藏其他",
    show_all: "顯示全部",
    quit: "結束 {app}",
    edit: "編輯",
    undo: "還原",
    redo: "重做",
    cut: "剪下",
    copy: "拷貝",
    paste: "貼上",
    select_all: "全選",
    window: "視窗",
    minimize: "縮到最小",
    zoom: "縮放",
    close_window: "關閉視窗",
};

const DE: Labels = Labels {
    about: "Über {app}",
    services: "Dienste",
    hide: "{app} ausblenden",
    hide_others: "Andere ausblenden",
    show_all: "Alle einblenden",
    quit: "{app} beenden",
    edit: "Bearbeiten",
    undo: "Widerrufen",
    redo: "Wiederholen",
    cut: "Ausschneiden",
    copy: "Kopieren",
    paste: "Einsetzen",
    select_all: "Alles auswählen",
    window: "Fenster",
    minimize: "Im Dock ablegen",
    zoom: "Zoomen",
    close_window: "Fenster schließen",
};

const ES: Labels = Labels {
    about: "Acerca de {app}",
    services: "Servicios",
    hide: "Ocultar {app}",
    hide_others: "Ocultar otros",
    show_all: "Mostrar todo",
    quit: "Salir de {app}",
    edit: "Edición",
    undo: "Deshacer",
    redo: "Rehacer",
    cut: "Cortar",
    copy: "Copiar",
    paste: "Pegar",
    select_all: "Seleccionar todo",
    window: "Ventana",
    minimize: "Minimizar",
    zoom: "Zoom",
    close_window: "Cerrar ventana",
};

const RU: Labels = Labels {
    about: "О программе {app}",
    services: "Службы",
    hide: "Скрыть {app}",
    hide_others: "Скрыть остальные",
    show_all: "Показать все",
    quit: "Завершить {app}",
    edit: "Правка",
    undo: "Отменить",
    redo: "Повторить",
    cut: "Вырезать",
    copy: "Копировать",
    paste: "Вставить",
    select_all: "Выбрать все",
    window: "Окно",
    minimize: "Свернуть",
    zoom: "Изменить масштаб",
    close_window: "Закрыть окно",
};

fn labels(language: &str) -> &'static Labels {
    match i18n::resolve_language(Some(language)) {
        "zh-CN" => &ZH_CN,
        "ja" => &JA,
        "ko" => &KO,
        "zh-TW" => &ZH_TW,
        "de" => &DE,
        "es" => &ES,
        "ru" => &RU,
        _ => &EN,
    }
}

pub fn apply(app: &AppHandle, language: &str) -> AppResult<()> {
    let labels = labels(language);
    let package = app.package_info();
    let name = package.name.as_str();
    let with_name = |label: &str| label.replace("{app}", name);
    let about = AboutMetadata {
        name: Some(name.to_string()),
        version: Some(package.version.to_string()),
        ..Default::default()
    };

    let app_menu = Submenu::with_items(
        app,
        name,
        true,
        &[
            &PredefinedMenuItem::about(app, Some(&with_name(labels.about)), Some(about))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::services(app, Some(labels.services))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::hide(app, Some(&with_name(labels.hide)))?,
            &PredefinedMenuItem::hide_others(app, Some(labels.hide_others))?,
            &PredefinedMenuItem::show_all(app, Some(labels.show_all))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::quit(app, Some(&with_name(labels.quit)))?,
        ],
    )?;
    let edit_menu = Submenu::with_items(
        app,
        labels.edit,
        true,
        &[
            &PredefinedMenuItem::undo(app, Some(labels.undo))?,
            &PredefinedMenuItem::redo(app, Some(labels.redo))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::cut(app, Some(labels.cut))?,
            &PredefinedMenuItem::copy(app, Some(labels.copy))?,
            &PredefinedMenuItem::paste(app, Some(labels.paste))?,
            &PredefinedMenuItem::select_all(app, Some(labels.select_all))?,
        ],
    )?;
    let window_menu = Submenu::with_items(
        app,
        labels.window,
        true,
        &[
            &PredefinedMenuItem::minimize(app, Some(labels.minimize))?,
            &PredefinedMenuItem::maximize(app, Some(labels.zoom))?,
            &PredefinedMenuItem::separator(app)?,
            &PredefinedMenuItem::close_window(app, Some(labels.close_window))?,
        ],
    )?;

    let menu = Menu::with_items(app, &[&app_menu, &edit_menu, &window_menu])?;
    app.set_menu(menu)?;
    window_menu.set_as_windows_menu_for_nsapp()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{labels, DE, EN, ES, JA, KO, RU, ZH_CN, ZH_TW};

    #[test]
    fn uses_the_app_language_and_falls_back_to_english() {
        assert_eq!(labels("zh-CN").quit, ZH_CN.quit);
        assert_eq!(labels("zh-Hant").quit, ZH_TW.quit);
        assert_eq!(labels("en-US").quit, EN.quit);
    }

    #[test]
    fn names_the_app_in_every_language() {
        for labels in [EN, ZH_CN, JA, KO, ZH_TW, DE, ES, RU] {
            for label in [labels.about, labels.hide, labels.quit] {
                assert!(label.contains("{app}"), "{label}");
            }
        }
    }
}
