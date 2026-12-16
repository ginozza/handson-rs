use serde::Serialize;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
    COINIT_MULTITHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationElement, IUIAutomationTreeWalker,
    TreeScope_Descendants,
};

#[derive(Debug, Clone, Serialize)]
pub struct UiaNode {
    pub name: String,
    pub control_type: String,
    pub automation_id: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

fn control_type_label(id: i32) -> &'static str {
    match id {
        50000 => "Button",
        50001 => "Calendar",
        50002 => "CheckBox",
        50003 => "ComboBox",
        50004 => "Edit",
        50005 => "Hyperlink",
        50006 => "Image",
        50007 => "ListItem",
        50008 => "List",
        50009 => "Menu",
        50010 => "MenuBar",
        50011 => "MenuItem",
        50012 => "ProgressBar",
        50013 => "RadioButton",
        50014 => "ScrollBar",
        50015 => "Slider",
        50016 => "Spinner",
        50017 => "StatusBar",
        50018 => "Tab",
        50019 => "TabItem",
        50020 => "Text",
        50021 => "ToolBar",
        50022 => "ToolTip",
        50023 => "Tree",
        50024 => "TreeItem",
        50025 => "Custom",
        50026 => "Group",
        50027 => "Thumb",
        50028 => "DataGrid",
        50029 => "DataItem",
        50030 => "Document",
        50031 => "SplitButton",
        50032 => "Window",
        50033 => "Pane",
        _ => "Unknown",
    }
}

fn elem_to_node(el: &IUIAutomationElement) -> Option<UiaNode> {
    unsafe {
        let name = el.CurrentName().ok().map(|b| b.to_string()).unwrap_or_default();
        let aid = el
            .CurrentAutomationId()
            .ok()
            .map(|b| b.to_string())
            .unwrap_or_default();
        let ctype = el.CurrentControlType().map(|c| c.0).unwrap_or(0);
        let rect = el.CurrentBoundingRectangle().ok()?;
        let w = rect.right - rect.left;
        let h = rect.bottom - rect.top;
        if w <= 0 || h <= 0 {
            return None;
        }
        if name.trim().is_empty() && aid.trim().is_empty() {
            return None;
        }
        Some(UiaNode {
            name,
            control_type: control_type_label(ctype).to_string(),
            automation_id: aid,
            x: rect.left,
            y: rect.top,
            width: w,
            height: h,
        })
    }
}

/// Read the active foreground window's accessible UI tree for instant screen reading & grounding.
pub fn inspect_foreground_uia(max_nodes: usize) -> Result<Vec<UiaNode>, String> {
    unsafe {
        let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
        let did_init = hr.is_ok();
        let res = (|| -> Result<Vec<UiaNode>, String> {
            let auto: IUIAutomation =
                CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                    .map_err(|e| format!("CUIAutomation init failed: {e}"))?;

            let focused = auto
                .GetFocusedElement()
                .or_else(|_| auto.GetRootElement())
                .map_err(|e| format!("GetFocusedElement failed: {e}"))?;

            // Walk up to top-level Window when possible so we capture full toolbar/dialog controls
            let walker: IUIAutomationTreeWalker = auto
                .ControlViewWalker()
                .map_err(|e| format!("ControlViewWalker failed: {e}"))?;
            let root = auto.GetRootElement().ok();
            let mut target = focused.clone();
            for _ in 0..8 {
                if let Ok(parent) = walker.GetParentElement(&target) {
                    if let Some(ref r) = root {
                        if auto.CompareElements(&parent, r).map(|b| b.as_bool()).unwrap_or(false) {
                            break;
                        }
                    }
                    target = parent;
                } else {
                    break;
                }
            }

            let cond = auto
                .CreateTrueCondition()
                .map_err(|e| format!("CreateTrueCondition failed: {e}"))?;
            let arr = target
                .FindAll(TreeScope_Descendants, &cond)
                .map_err(|e| format!("UIA FindAll failed: {e}"))?;
            let len = arr.Length().unwrap_or(0).min(max_nodes as i32);
            let mut out = Vec::with_capacity(len.max(0) as usize);
            for idx in 0..len {
                if let Ok(el) = arr.GetElement(idx) {
                    if let Some(node) = elem_to_node(&el) {
                        out.push(node);
                    }
                }
            }
            Ok(out)
        })();
        if did_init {
            CoUninitialize();
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::control_type_label;

    #[test]
    fn maps_common_uia_control_types() {
        assert_eq!(control_type_label(50000), "Button");
        assert_eq!(control_type_label(50004), "Edit");
        assert_eq!(control_type_label(50032), "Window");
    }
}
