use super::*;

const PROMPT: &str = "\x1b[1m Do you trust the files in this folder?\x1b[0m\r\n \x1b[36m\u{276f} 1. Yes, I trust this folder\x1b[0m\r\n   2. No, exit\r\n";
const MAIN_UI: &str = "\x1b]0;project\x07\x1b[2J\x1b[H\u{256d}\u{2500} Welcome to Claude Code \u{2500}\u{256e}\r\n> Try \"how does this project work?\"\r\n? for shortcuts";

#[test]
fn recognises_codexs_folder_question() {
    for text in [
        "Folder access\r\n Trust this folder? Codex can read, edit, and run files here",
        "Do you trust the contents of this directory? Working with untrusted contents",
    ] {
        assert!(contains_trust_prompt(text));
    }
}

/// Without the wait for Claude's input box, which has tests of its own.
fn opts() -> StartupOptions {
    StartupOptions {
        box_timeout: Duration::ZERO,
        ..Default::default()
    }
}

#[test]
fn recognises_the_dialog_in_its_wordings_and_escape_styles() {
    assert!(contains_trust_prompt(PROMPT));
    assert!(contains_trust_prompt(
        "Is this a project you created or one you trust?"
    ));
    assert!(contains_trust_prompt(
        "Quick safety check: Is this a project you trust?"
    ));
    assert!(contains_trust_prompt("DO YOU TRUST this workspace"));
    // Words placed with cursor moves instead of spaces.
    assert!(contains_trust_prompt(
        "Yes,\x1b[1CI\x1b[1Ctrust\x1b[1Cthis\x1b[1Cfolder"
    ));
    assert!(!contains_trust_prompt(MAIN_UI));
    assert!(!contains_trust_prompt(
        "I trust my tests; session management"
    ));
}

#[test]
fn without_a_prompt_it_proceeds_shortly_after_the_title() {
    let mut g = TrustGate::new(0);
    assert_eq!(g.poll(1500, &opts()), GateState::Wait, "nothing printed");
    g.on_output(
        b"Loading your configuration, one moment please, thank you",
        1000,
    );
    assert_eq!(
        g.poll(15_000, &opts()),
        GateState::Wait,
        "output is not ready"
    );
    g.on_output(MAIN_UI.as_bytes(), 2000);
    assert_eq!(g.poll(3499, &opts()), GateState::Wait);
    assert_eq!(g.poll(3500, &opts()), GateState::Proceed);
}

#[test]
fn a_slow_start_settles_longer_after_the_title() {
    for (at, settle) in [(2_000, 1_500), (30_000, 6_000), (200_000, 10_000)] {
        let mut g = TrustGate::codex(0);
        g.on_output(&title("px1"), at);
        assert_eq!(g.poll(at + settle - 1, &opts()), GateState::Wait, "{at}");
        assert_eq!(g.poll(at + settle, &opts()), GateState::Proceed, "{at}");
    }
}

#[test]
fn without_a_title_claude_needs_a_clear_screen() {
    let mut g = TrustGate::new(0);
    g.expect_startup();
    // Nothing visible: never ready, and dropped in the end.
    g.on_output(b"\x1b[?2004h", 100);
    assert!(!g.screen_check_due(200_000, &opts()));
    assert_eq!(g.poll(299_999, &opts()), GateState::Wait);
    assert_eq!(g.poll(300_000, &opts()), GateState::Expired);

    let mut g = TrustGate::new(0);
    g.on_output(MAIN_UI.replace("\x1b]0;project\x07", "").as_bytes(), 1_000);
    assert!(!g.screen_check_due(20_999, &opts()));
    assert_eq!(g.poll(30_000, &opts()), GateState::Wait, "time alone");
    assert!(g.screen_check_due(21_000, &opts()));
    assert!(!g.screen_check_due(21_500, &opts()));
    g.on_screen(MAIN_UI, 21_000, &opts());
    assert!(!g.starting_slowly());
    assert_eq!(g.poll(21_000, &opts()), GateState::Proceed);

    // Claude has no loading screen, and a word in the text is not one for Codex.
    for (mut g, screen) in [
        (TrustGate::new(0), "loading"),
        (TrustGate::codex(0), "downloading"),
    ] {
        g.on_output(MAIN_UI.replace("\x1b]0;project\x07", "").as_bytes(), 0);
        g.on_screen(screen, 60_000, &opts());
        assert!(!g.blocked(), "{screen}");
    }
}

/// A Codex with no title, its window drawn at 1 s and looked at when due.
fn untitled_codex() -> TrustGate {
    let mut g = TrustGate::codex(0);
    g.expect_startup();
    g.on_output(CODEX_UI.as_bytes(), 1_000);
    assert!(!g.screen_check_due(60_999, &opts()));
    assert!(g.screen_check_due(61_000, &opts()));
    g
}

#[test]
fn codex_is_never_ready_without_its_title_but_asks_the_user() {
    let mut g = untitled_codex();
    g.on_user_input(b"\r", 5_000);
    assert!(!g.starting_slowly());
    assert_eq!(g.poll(61_000, &opts()), GateState::Wait);
    g.on_screen(CODEX_UI, 61_000, &opts());
    assert!(g.starting_slowly());
    assert_eq!(g.waiting_on(), None);
    // Not dropped after the five minutes of a dialog, only after fifteen.
    assert_eq!(g.poll(899_999, &opts()), GateState::Wait);
    assert_eq!(g.poll(900_000, &opts()), GateState::Expired);
    // Arrow keys and terminal replies say nothing.
    g.on_user_input(b"\x1b[B", 62_000);
    g.on_user_input(b"\x1b\r", 62_000);
    assert!(g.starting_slowly());
    g.on_user_input(b"\r", 70_000);
    assert!(!g.starting_slowly());
    assert_eq!(g.poll(71_499, &opts()), GateState::Wait);
    assert_eq!(g.poll(71_500, &opts()), GateState::Proceed);
    // The screen looked at before typing still counts.
    g.on_screen(SANDBOX_PROMPT, 71_600, &opts());
    assert_eq!(g.poll(80_000, &opts()), GateState::Wait);
}

#[test]
fn a_title_or_a_question_replaces_the_slow_start_notice() {
    let mut g = untitled_codex();
    g.on_screen(CODEX_UI, 61_000, &opts());
    g.on_output(&title("px1"), 62_000);
    assert!(!g.starting_slowly());

    let mut g = untitled_codex();
    g.on_screen(CODEX_UI, 61_000, &opts());
    g.on_output(SANDBOX_PROMPT.as_bytes(), 62_000);
    assert!(!g.starting_slowly());
    assert!(g.waiting_on().is_some());
}

#[test]
fn a_dialog_on_the_screen_holds_also_when_the_output_did_not_show_it() {
    let mut g = TrustGate::codex(0);
    g.on_output(&title("px1"), 100);
    g.on_screen(SANDBOX_PROMPT, 2_000, &opts());
    assert!(g.holding() && g.blocked());
    g.on_screen(SANDBOX_PROMPT, 100_000, &opts());
    assert_eq!(g.poll(302_000, &opts()), GateState::Expired);
    g.on_user_input(b"\r", 302_000);
    g.on_output(CODEX_UI.as_bytes(), 302_100);
    // Words left above the UI after the answer are not a new question.
    g.on_screen(SANDBOX_PROMPT, 302_200, &opts());
    assert!(!g.blocked());
}
#[test]
fn holds_while_the_prompt_is_unanswered_and_expires() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 500);
    assert!(g.holding());
    assert_eq!(g.poll(1500, &opts()), GateState::Wait);
    assert_eq!(g.poll(60_000, &opts()), GateState::Wait);
    assert_eq!(g.poll(300_500, &opts()), GateState::Expired);
}

#[test]
fn output_without_user_input_never_releases_the_hold() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 500);
    g.on_output(MAIN_UI.as_bytes(), 800);
    assert!(g.holding());
    assert_eq!(g.poll(20_000, &opts()), GateState::Wait);
}

#[test]
fn released_after_the_answer_new_output_and_the_settle_time() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 500);
    g.on_user_input(b"\r", 600);
    assert_eq!(g.poll(2000, &opts()), GateState::Wait, "no new output yet");
    g.on_output(MAIN_UI.as_bytes(), 3000);
    assert!(!g.holding());
    assert_eq!(g.poll(3000, &opts()), GateState::Wait, "settling");
    assert_eq!(g.poll(4499, &opts()), GateState::Wait);
    assert_eq!(g.poll(4500, &opts()), GateState::Proceed);
}

#[test]
fn a_redraw_of_the_prompt_restarts_the_wait() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 500);
    g.on_user_input(b"\x1b[B", 600); // Down only moves the selection
    g.on_output(PROMPT.as_bytes(), 600);
    g.on_output(MAIN_UI.as_bytes(), 650); // (even unrelated output is not an answer)
    assert!(g.holding());
    g.on_user_input(b"\r", 600); // Enter
    g.on_output(b"\x1b[2K", 700); // a few escapes are not the main UI yet
    assert!(g.holding());
    g.on_output(MAIN_UI.as_bytes(), 800);
    assert!(!g.holding());
    // Late redraw of the dialog during the settle time resets it.
    g.on_output(PROMPT.as_bytes(), 1000);
    assert!(g.holding());
    g.on_output(MAIN_UI.as_bytes(), 1100);
    assert_eq!(g.poll(2599, &opts()), GateState::Wait);
    assert_eq!(g.poll(2600, &opts()), GateState::Proceed);
}

#[test]
fn prompt_split_across_chunks_is_found() {
    let mut g = TrustGate::new(0);
    g.on_output(b"\x1b[1mDo you tr", 10);
    assert!(!g.holding());
    g.on_output(b"ust the files in this folder?", 20);
    assert!(g.holding());
}

#[test]
fn user_input_before_the_prompt_does_not_count_as_an_answer() {
    let mut g = TrustGate::new(0);
    g.on_user_input(b"\r", 600);
    g.on_output(PROMPT.as_bytes(), 500);
    g.on_output(MAIN_UI.as_bytes(), 600);
    assert!(g.holding());
}

const MCP_PROMPT: &str = "\x1b[1m New MCP server found in .mcp.json: studio\x1b[0m\r\n\r\n \x1b[36m\u{276f} 1. Use this and all future MCP servers in this project\x1b[0m\r\n   2. Use this MCP server\r\n   3. Continue without using this MCP server\r\n";
const API_KEY_PROMPT: &str = "Detected a custom API key in your environment\r\nsk-ant-...xyz\r\nDo you want to use this API key?\r\n \u{276f} 1. Yes\r\n   2. No (recommended)\r\n";

#[test]
fn recognises_the_mcp_approval_and_api_key_dialogs() {
    assert!(contains_trust_prompt(MCP_PROMPT));
    assert!(contains_trust_prompt(
        "3 new MCP servers found in .mcp.json"
    ));
    assert!(contains_trust_prompt(
        "Continue\x1b[1Cwithout\x1b[1Cusing\x1b[1Cthese\x1b[1CMCP\x1b[1Cservers"
    ));
    assert!(contains_trust_prompt(API_KEY_PROMPT));
    // Talking about MCP servers is not the dialog.
    assert!(!contains_trust_prompt(
        "You can add an MCP server with `claude mcp add`; my API key is set."
    ));
    assert!(!contains_trust_prompt(MAIN_UI));
}

#[test]
fn the_mcp_dialog_holds_the_startup_input_until_answered() {
    let mut g = TrustGate::new(0);
    g.on_output(MCP_PROMPT.as_bytes(), 500);
    assert!(g.holding());
    assert_eq!(g.poll(5_000, &opts()), GateState::Wait);
    // Moving the selection is not an answer.
    g.on_user_input(b"\x1b[B", 600);
    g.on_output(MCP_PROMPT.as_bytes(), 5_100);
    assert!(g.holding());
    g.on_user_input(b"\r", 600);
    g.on_output(MAIN_UI.as_bytes(), 6_000);
    assert!(!g.holding());
    assert_eq!(g.poll(7_499, &opts()), GateState::Wait);
    assert_eq!(g.poll(7_500, &opts()), GateState::Proceed);
}

#[test]
fn the_api_key_dialog_holds_and_expires_like_the_trust_dialog() {
    let mut g = TrustGate::new(0);
    g.on_output(API_KEY_PROMPT.as_bytes(), 100);
    assert!(g.holding());
    assert_eq!(g.poll(300_099, &opts()), GateState::Wait);
    assert_eq!(g.poll(300_100, &opts()), GateState::Expired);
    // A digit answers it.
    g.on_user_input(b"2", 399_000);
    g.on_output(MAIN_UI.as_bytes(), 400_000);
    // Such a slow start settles the longest.
    assert_eq!(g.poll(410_000, &opts()), GateState::Proceed);
}

const BYPASS_PROMPT: &str = "WARNING: Claude Code running in Bypass Permissions mode\r\n \u{276f} No, exit\r\n   Yes, I accept\r\n";
const SANDBOX_PROMPT: &str = "Set up the Codex agent sandbox to protect your files and control network access.\r\n> 1. Set up default sandbox (requires Administrator permissions)\r\n  2. Use non-admin sandbox (higher risk if prompt injected)\r\n  3. Quit\r\n";
const SETTING_UP: &str = "Setting up sandbox...\r\nInput disabled until setup completes.\r\n";
const CODEX_UI: &str = "\x1b[2J>_ OpenAI Codex (v0.180.0) Ask Codex to do anything ? for shortcuts";

fn title(t: &str) -> Vec<u8> {
    format!("\x1b]0;{t}\x07").into_bytes()
}

#[test]
fn recognises_the_bypass_and_sandbox_screens_and_the_one_shown_last() {
    use DialogKind::{BypassMode, FolderTrust, Sandbox};
    assert_eq!(detect(BYPASS_PROMPT), Some(Screen::Dialog(BypassMode)));
    assert_eq!(detect(SANDBOX_PROMPT), Some(Screen::Dialog(Sandbox)));
    assert_eq!(detect(SETTING_UP), Some(Screen::Progress));
    assert_eq!(detect("\u{23f5}\u{23f5} bypass permissions on"), None);
    assert_eq!(
        detect(&format!("{PROMPT}{BYPASS_PROMPT}")),
        Some(Screen::Dialog(BypassMode))
    );
    assert_eq!(
        detect(&format!("{BYPASS_PROMPT}{PROMPT}")),
        Some(Screen::Dialog(FolderTrust))
    );
}

#[test]
fn each_kind_of_dialog_needs_its_own_answer() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 100);
    g.on_user_input(b"\r", 200);
    g.on_output(BYPASS_PROMPT.as_bytes(), 300);
    g.on_output(MAIN_UI.as_bytes(), 400);
    assert!(g.holding(), "the first answer is not for the second dialog");
    assert_eq!(g.poll(5_000, &opts()), GateState::Wait);
    g.on_user_input(b"2", 5_100);
    g.on_output(MAIN_UI.as_bytes(), 5_200);
    assert_eq!(g.poll(6_700, &opts()), GateState::Proceed);
}

#[test]
fn terminal_replies_and_mouse_reports_are_no_answer() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 100);
    for data in ["\x1b[12;34R", "\x1b[?62;4c", "\x1b[<0;12;34M"] {
        g.on_user_input(data.as_bytes(), 200);
    }
    g.on_output(MAIN_UI.as_bytes(), 300);
    assert!(g.holding());
}

#[test]
fn a_redraw_of_the_answered_dialog_needs_no_second_answer() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 100);
    g.on_user_input(b"\r", 200);
    g.on_output(PROMPT.as_bytes(), 250);
    assert_eq!(g.waiting_on(), None);
    g.on_output(MAIN_UI.as_bytes(), 300);
    assert_eq!(g.poll(1_800, &opts()), GateState::Proceed);
}

#[test]
fn a_progress_screen_holds_without_an_answer_and_longer() {
    let mut g = TrustGate::new(0);
    g.on_output(SETTING_UP.as_bytes(), 1_000);
    assert_eq!(g.waiting_on(), Some(Screen::Progress));
    g.on_user_input(b"\r", 2_000);
    // A spinner redraws one glyph.
    g.on_output("\x1b[1;1H\u{2819}".as_bytes(), 3_000);
    assert_eq!(g.poll(600_000, &opts()), GateState::Wait);
    assert_eq!(g.poll(901_000, &opts()), GateState::Expired);
    // Its clock and other output prove nothing; the screen does.
    g.on_output(MAIN_UI.as_bytes(), 400_000);
    assert!(g.holding());
    assert!(g.screen_check_due(400_000, &opts()));
    assert!(!g.screen_check_due(400_500, &opts()));
    g.on_screen(SETTING_UP, 400_000, &opts());
    assert!(g.holding());
    assert_eq!(g.poll(1_299_999, &opts()), GateState::Wait);
    g.on_output(&title("px1"), 450_000);
    g.on_screen(CODEX_UI, 500_000, &opts());
    assert!(!g.holding());
    assert_eq!(g.poll(501_500, &opts()), GateState::Proceed);
}

#[test]
fn a_failed_sandbox_setup_asks_again() {
    const FAILED: &str = "Couldn't set up your sandbox with Administrator permissions\r\n> 1. Try setting up admin sandbox again\r\n  2. Use Codex with non-admin sandbox\r\n  3. Quit";
    // The second question, and also the first one again.
    for again in [FAILED, SANDBOX_PROMPT] {
        let mut g = TrustGate::codex(0);
        g.on_output(SANDBOX_PROMPT.as_bytes(), 100);
        g.on_user_input(b"\r", 200);
        g.on_output(SETTING_UP.as_bytes(), 300);
        g.on_output(again.as_bytes(), 400);
        assert!(matches!(g.waiting_on(), Some(Screen::Dialog(_))));
        g.on_output(CODEX_UI.as_bytes(), 500);
        assert!(g.holding(), "needs an answer of its own");
        g.on_user_input(b"2", 600);
        g.on_output(CODEX_UI.as_bytes(), 700);
        assert!(!g.holding());
    }
}

#[test]
fn the_timeout_counts_from_the_last_answer() {
    let mut g = TrustGate::new(0);
    g.on_output(PROMPT.as_bytes(), 100);
    g.on_user_input(b"\r", 200_000);
    assert_eq!(g.poll(499_999, &opts()), GateState::Wait);
    assert_eq!(g.poll(500_000, &opts()), GateState::Expired);
}

#[test]
fn codex_waits_for_its_title_and_never_past_a_dialog() {
    let mut g = TrustGate::codex(0);
    g.expect_startup();
    g.on_output(b"\x1b[?2004h", 100);
    assert_eq!(g.poll(30_000, &opts()), GateState::Wait);
    // A dialog drawn late still holds, also past the fallback times.
    g.on_output(SANDBOX_PROMPT.as_bytes(), 31_000);
    assert_eq!(g.poll(200_000, &opts()), GateState::Wait);
    g.on_user_input(b"\r", 200_000);
    g.on_output(SETTING_UP.as_bytes(), 200_100);
    assert_eq!(g.poll(300_000, &opts()), GateState::Wait);
    // Codex may set its title during the setup.
    g.on_output(&title("px1"), 310_000);
    assert!(g.holding());
    g.on_screen(CODEX_UI, 320_000, &opts());
    assert_eq!(g.poll(321_499, &opts()), GateState::Wait);
    assert_eq!(g.poll(321_500, &opts()), GateState::Proceed);

    // The folder question comes before the title.
    let mut g = TrustGate::codex(0);
    g.on_output(PROMPT.as_bytes(), 100);
    g.on_user_input(b"\r", 200);
    g.on_output(&title("px1"), 300);
    assert_eq!(g.poll(1_799, &opts()), GateState::Wait);
    assert_eq!(g.poll(1_800, &opts()), GateState::Proceed);
    // Its sandbox question may follow at once.
    g.on_output(SANDBOX_PROMPT.as_bytes(), 1_000);
    assert!(g.holding());
}

#[test]
fn a_program_path_is_no_title_of_codex_or_claude() {
    let mut g = TrustGate::codex(0);
    g.expect_startup();
    g.on_output(&title("C:\\tools\\codex.exe"), 10);
    assert_eq!(g.poll(5_000, &opts()), GateState::Wait);
    g.on_output(&title("\u{280b} px1"), 6_000);
    // Its sandbox question may still be drawn after the title.
    assert_eq!(g.poll(7_499, &opts()), GateState::Wait);
    assert_eq!(g.poll(7_500, &opts()), GateState::Proceed);
}
#[test]
fn the_gate_closes_when_startup_is_over() {
    // Codex: a while after its title; anyone: Enter in a ready CLI, when nothing is asked.
    let mut codex = TrustGate::codex(0);
    codex.on_output(&title("px1"), 0);
    codex.on_output(b"x", 10_000);
    let mut claude = TrustGate::new(0);
    claude.on_output(MAIN_UI.as_bytes(), 100);
    claude.on_user_input(b"hi\r", 200);
    for g in [&mut codex, &mut claude] {
        g.on_output(PROMPT.as_bytes(), 10_300);
        assert!(!g.holding());
    }
    // Output alone is not ready: Enter does not close.
    let mut g = TrustGate::new(0);
    g.on_output(b"some output of a CLI that is still starting up", 100);
    g.on_user_input(b"\r", 200);
    assert!(!g.is_closed());
    // With startup input to write, only the manager closes it.
    let mut g = TrustGate::new(0);
    g.expect_startup();
    g.on_output(MAIN_UI.as_bytes(), 100);
    g.on_user_input(b"\r", 200);
    g.on_output(PROMPT.as_bytes(), 300);
    assert!(g.holding());
    g.close();
    assert!(!g.holding());
}

#[test]
fn the_words_being_typed_are_no_dialog() {
    let mut g = TrustGate::codex(0);
    g.typing("why does it say 'trust this folder' while loading?");
    g.on_output(b"> why does it say 'trust this folder' while loading?", 100);
    g.on_screen(
        "> why does it say 'trust this folder' while loading?",
        200,
        &opts(),
    );
    assert!(!g.blocked());
    // The real question has other words too.
    g.on_output(PROMPT.as_bytes(), 300);
    assert!(g.holding());
}
#[test]
fn program_paths_are_not_titles() {
    for t in [
        "C:\\Users\\a\\AppData\\opencode.exe",
        "C:\\WINDOWS\\system32\\cmd.exe",
        "C:\\WINDOWS\\system32\\cmd.exe /c C:\\npm\\codex.CMD --yolo",
        "cmd.exe",
        "npm exec codex",
        "/usr/bin/x.ps1",
    ] {
        assert!(looks_like_program(t), "{t}");
    }
    for t in [
        "px1",
        "example.com",
        "\u{280b} px1",
        "fix a/b | px1",
        "OpenCode",
        "executor",
    ] {
        assert!(!looks_like_program(t), "{t}");
    }
}

#[test]
fn opencode_waits_for_its_own_title() {
    let mut gate = TitleGate::opencode(0);
    gate.on_output(&title("C:\\x\\opencode.exe"), 10);
    assert_eq!(gate.poll(5_000, &opts()), GateState::Wait);
    gate.on_output(b"\x1b]0;Open", 5_300);
    assert!(gate.on_output(b"Code\x07", 5_300));
    assert_eq!(gate.poll(6_799, &opts()), GateState::Wait);
    assert_eq!(gate.poll(6_800, &opts()), GateState::Proceed);
    assert!(TitleGate::opencode(0).on_output(&title("OC | fix it"), 1));
}

#[test]
fn the_title_fallback_starts_with_something_visible() {
    let mut gate = TitleGate::opencode(0);
    gate.on_output(
        &title("C:\\a\\very\\long\\path\\to\\the\\program\\opencode.exe"),
        10,
    );
    assert_eq!(gate.poll(119_999, &opts()), GateState::Wait);
    assert_eq!(gate.poll(120_000, &opts()), GateState::Proceed);
    gate.on_output(MAIN_UI.as_bytes(), 40_000);
    assert_eq!(gate.poll(59_999, &opts()), GateState::Wait);
    assert_eq!(gate.poll(60_000, &opts()), GateState::Proceed);
}

#[test]
fn opencode_shows_the_chosen_model() {
    use ShownModel::{Chosen, Hosted, Unclear};
    for (screen, chosen, expected) in [
        ("┃ Ask anything\n┃  Build · m2 mock\n~/x", "mock/m2", Chosen),
        (
            "▣ Build · m2 · 1.2s\n┃  Build · m2 mock · high",
            "mock/m2",
            Chosen,
        ),
        (
            "Build · Claude Sonnet 4.5 Anthropic",
            "anthropic/claude-sonnet-4-5-20250929",
            Chosen,
        ),
        ("Build · Claude Sonnet 5 Anthropic", "", Chosen),
        ("Build · Big Pickle OpenCode", "opencode/big-pickle", Chosen),
        ("Build · Big Pickle OpenCode", "mock/m2", Hosted),
        ("Build · Big Pickle OpenCode", "", Hosted),
        (
            "Build · Claude Opus 5 Anthropic",
            "anthropic/claude-sonnet-5",
            Unclear,
        ),
        ("", "mock/m2", Unclear),
        (
            "Ask anything... tab agents  ctrl+p commands",
            "mock/m2",
            Unclear,
        ),
        ("┃  Build · No provider selected", "", Unclear),
        ("one two · three", "", Unclear),
        ("┃  Build · m2 (unavailable) mock", "mock/m2", Unclear),
        // The conversation of a resumed session, before the input box is ready.
        ("▣ Build · m2 · 343ms", "mock/m2", Unclear),
        (
            "▣ Build · m2 · 1m 2.5s\nBuild · No provider selected",
            "mock/m2",
            Unclear,
        ),
    ] {
        assert_eq!(shown_model(screen, chosen), expected, "{screen} / {chosen}");
    }
}

#[test]
fn a_prompt_never_goes_to_a_hosted_model_instead_of_the_chosen_one() {
    use ShownModel::{Chosen, Hosted, Unclear};
    let mut gate = TitleGate::opencode(0);
    gate.on_output(&title("OpenCode"), 1_000);
    let ok = |shown, chosen, now| gate.model_ok(shown, chosen, now, &StartupOptions::default());
    assert!(ok(Chosen, "mock/m2", 1_000));
    assert!(!ok(Unclear, "mock/m2", 20_999) && ok(Unclear, "mock/m2", 21_000));
    assert!(!ok(Hosted, "mock/m2", 10_000_000));
    assert!(!ok(Hosted, "", 5_999) && ok(Hosted, "", 6_000));
}

const INPUT_BOX: &str = "Welcome\n\u{2500}\u{2500}\u{2500}\n\u{276f} \n\u{2500}\u{2500}\u{2500}";

#[test]
fn claude_is_ready_once_its_input_box_shows() {
    let options = StartupOptions::default();
    let mut g = TrustGate::new(0);
    g.expect_startup();
    g.on_output(MAIN_UI.as_bytes(), 1_000);
    assert_eq!(g.poll(20_000, &options), GateState::Wait, "no box seen");
    assert!(!g.screen_check_due(2_499, &options));
    assert!(g.screen_check_due(2_500, &options), "look for the box");
    assert!(!g.screen_check_due(2_600, &options), "not more often");
    g.on_screen(INPUT_BOX, 3_500, &options);
    assert_eq!(g.poll(3_500, &options), GateState::Proceed);
    assert!(!g.screen_check_due(9_000, &options));
    // A question takes the box away.
    g.on_output(PROMPT.as_bytes(), 4_000);
    g.on_user_input(b"\r", 5_000);
    g.on_output(MAIN_UI.as_bytes(), 6_000);
    assert_eq!(g.poll(8_000, &options), GateState::Wait);
    g.on_screen(INPUT_BOX, 8_000, &options);
    assert_eq!(g.poll(8_000, &options), GateState::Proceed);
}

#[test]
fn an_unknown_layout_only_costs_time() {
    let options = StartupOptions::default();
    let mut g = TrustGate::new(0);
    g.on_output(MAIN_UI.as_bytes(), 1_000);
    assert_eq!(g.poll(22_499, &options), GateState::Wait);
    assert_eq!(g.poll(22_500, &options), GateState::Proceed);
}

#[test]
fn claudes_auto_mode_question_holds_until_it_left_the_screen() {
    const ASKS: &str = "Make auto mode your default permission mode?\r\n\u{276f} Yes, set auto mode as my default permission mode\r\n  No, keep manual mode\r\n enter to confirm \u{b7} esc to decline";
    let mut g = TrustGate::new(0);
    g.expect_startup();
    g.on_output(MAIN_UI.as_bytes(), 100);
    g.on_output(ASKS.as_bytes(), 1_000);
    assert!(g.holding());
    let report = g.waiting_on().expect("asks").report();
    assert_eq!(
        report.waiting_text.as_deref(),
        Some("Make auto mode the default?")
    );
    assert_eq!(g.poll(60_000, &opts()), GateState::Wait);
    // Esc or a letter closes it: only the screen tells.
    g.on_user_input(b"\x1b", 60_000);
    assert!(g.screen_check_due(60_100, &opts()));
    g.on_screen(ASKS, 60_100, &opts());
    assert!(g.holding());
    g.on_screen("\u{2500}\u{2500}\u{2500}\n\u{276f} \n", 61_200, &opts());
    assert_eq!(g.poll(61_300, &opts()), GateState::Wait);
    assert_eq!(g.poll(62_700, &opts()), GateState::Proceed);
}

#[test]
fn a_codex_that_takes_its_title_back_is_closing() {
    let mut g = TrustGate::codex(0);
    g.expect_startup();
    g.on_output(&title("px1"), 100);
    g.on_output(SANDBOX_PROMPT.as_bytes(), 1_000);
    // The user chooses "Quit".
    g.on_user_input(b"\r", 90_000);
    g.on_output(CODEX_UI.as_bytes(), 90_100);
    g.on_output(&title(""), 90_200);
    assert_eq!(g.poll(95_000, &opts()), GateState::Wait);
    // A new title says that it is ready after all.
    g.on_output(&title("px1"), 96_000);
    assert_eq!(g.poll(120_000, &opts()), GateState::Proceed);
}
