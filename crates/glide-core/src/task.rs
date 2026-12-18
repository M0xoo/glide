//! Tasks and the focus stack.
//!
//! The agent keeps one *current* task on the real screen. A focus switch ("wait, reply to
//! this first") pushes the current task onto a stack; finishing the interruption pops it
//! back. Steps and facts are the agent's live plan, shown to the user as it changes.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepStatus {
    Pending,
    Active,
    Done,
    Failed,
    Skipped,
}

impl StepStatus {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "active" | "doing" | "in_progress" | "running" => Self::Active,
            "done" | "complete" | "completed" => Self::Done,
            "failed" | "error" => Self::Failed,
            "skipped" | "dropped" | "cancelled" => Self::Skipped,
            _ => Self::Pending,
        }
    }

    pub fn is_finished(self) -> bool {
        matches!(self, Self::Done | Self::Failed | Self::Skipped)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub text: String,
    pub status: StepStatus,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: u64,
    pub title: String,
    pub steps: Vec<Step>,
    /// Named results later steps depend on ("invoice_total" → "$420").
    pub facts: Vec<(String, String)>,
}

impl Task {
    pub fn active_step(&self) -> Option<(usize, &Step)> {
        self.steps
            .iter()
            .enumerate()
            .find(|(_, s)| s.status == StepStatus::Active)
            .or_else(|| self.steps.iter().enumerate().find(|(_, s)| !s.status.is_finished()))
    }

    /// (finished, total)
    pub fn progress(&self) -> (usize, usize) {
        (self.steps.iter().filter(|s| s.status.is_finished()).count(), self.steps.len())
    }

    /// One line for "where were we": title plus the step it stopped at.
    pub fn resume_line(&self) -> String {
        match self.active_step() {
            Some((i, s)) => format!("“{}” at step {} of {}: {}", self.title, i + 1, self.steps.len(), s.text),
            None => format!("“{}”", self.title),
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct TaskStack {
    current: Option<Task>,
    paused: Vec<Task>,
    next_id: u64,
}

impl TaskStack {
    pub fn current(&self) -> Option<&Task> {
        self.current.as_ref()
    }

    /// Paused tasks, most recently paused last.
    pub fn paused(&self) -> &[Task] {
        &self.paused
    }

    fn new_task(&mut self, title: String) -> Task {
        self.next_id += 1;
        Task { id: self.next_id, title, steps: Vec::new(), facts: Vec::new() }
    }

    /// Replace the current plan (the agent re-plans freely). Creates the task if needed.
    pub fn set_plan(&mut self, title: Option<String>, steps: Option<Vec<Step>>, facts: Vec<(String, String)>) -> &Task {
        if self.current.is_none() {
            let t = self.new_task(title.clone().unwrap_or_else(|| "Task".into()));
            self.current = Some(t);
        }
        let task = self.current.as_mut().expect("current set above");
        if let Some(title) = title {
            task.title = title;
        }
        if let Some(steps) = steps {
            task.steps = steps;
        }
        for (k, v) in facts {
            match task.facts.iter_mut().find(|(key, _)| *key == k) {
                Some(slot) => slot.1 = v,
                None => task.facts.push((k, v)),
            }
        }
        task
    }

    /// Focus switch: park the current task and start `title` on top of it.
    pub fn push(&mut self, title: String) -> Option<&Task> {
        let parked = self.current.take();
        if let Some(t) = parked {
            self.paused.push(t);
        }
        let t = self.new_task(title);
        self.current = Some(t);
        self.paused.last()
    }

    /// Finish the current task and resume the most recently parked one, if any.
    pub fn finish(&mut self) -> Option<&Task> {
        self.current = self.paused.pop();
        self.current.as_ref()
    }

    /// Drop everything (user said "never mind").
    pub fn clear(&mut self) {
        self.current = None;
        self.paused.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn steps(texts: &[(&str, StepStatus)]) -> Vec<Step> {
        texts.iter().map(|(t, s)| Step { text: t.to_string(), status: *s }).collect()
    }

    #[test]
    fn plan_creates_then_updates_and_merges_facts() {
        let mut s = TaskStack::default();
        s.set_plan(Some("Book flight".into()), Some(steps(&[("Open site", StepStatus::Active)])), vec![("date".into(), "Mon".into())]);
        let t = s.set_plan(None, None, vec![("date".into(), "Tue".into()), ("seat".into(), "window".into())]);
        assert_eq!(t.title, "Book flight");
        assert_eq!(t.facts, vec![("date".into(), "Tue".into()), ("seat".into(), "window".into())]);
        assert_eq!(t.steps.len(), 1);
    }

    #[test]
    fn focus_switch_parks_and_resumes_in_lifo_order() {
        let mut s = TaskStack::default();
        s.set_plan(Some("Book flight".into()), Some(steps(&[("Pick date", StepStatus::Done), ("Pay", StepStatus::Active)])), vec![]);
        let parked = s.push("Reply on Slack".into()).cloned().unwrap();
        assert_eq!(parked.title, "Book flight");
        assert_eq!(s.current().unwrap().title, "Reply on Slack");
        s.push("Check calendar".into());
        assert_eq!(s.paused().len(), 2);
        assert_eq!(s.finish().unwrap().title, "Reply on Slack");
        let resumed = s.finish().unwrap();
        assert_eq!(resumed.resume_line(), "“Book flight” at step 2 of 2: Pay");
        assert!(s.finish().is_none());
    }

    #[test]
    fn active_step_falls_back_to_first_unfinished() {
        let t = Task { id: 1, title: "t".into(), facts: vec![], steps: steps(&[("a", StepStatus::Done), ("b", StepStatus::Pending)]) };
        assert_eq!(t.active_step().unwrap().0, 1);
        assert_eq!(t.progress(), (1, 2));
    }

    #[test]
    fn status_parsing_is_forgiving() {
        assert_eq!(StepStatus::parse("In_Progress"), StepStatus::Active);
        assert_eq!(StepStatus::parse("completed"), StepStatus::Done);
        assert_eq!(StepStatus::parse("whatever"), StepStatus::Pending);
    }
}
