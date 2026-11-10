//! Findings collected by the checks.

pub struct Finding {
    pub check: &'static str,
    pub location: String,
    pub message: String,
}

#[derive(Default)]
pub struct Report {
    findings: Vec<Finding>,
}

impl Report {
    pub fn add(
        &mut self,
        check: &'static str,
        location: impl Into<String>,
        message: impl Into<String>,
    ) {
        self.findings.push(Finding {
            check,
            location: location.into(),
            message: message.into(),
        });
    }

    pub fn is_clean(&self) -> bool {
        self.findings.is_empty()
    }

    /// One line per finding: `[check] location: message`.
    pub fn render(&self) -> String {
        self.findings
            .iter()
            .map(|f| format!("[{}] {}: {}\n", f.check, f.location, f.message))
            .collect()
    }

    pub fn print(&self) {
        if self.is_clean() {
            println!("xtask: all checks passed");
        } else {
            print!("{}", self.render());
            println!("xtask: {} problem(s) found", self.findings.len());
        }
    }
}
