package main

import (
	"strings"
	"testing"

	tea "github.com/charmbracelet/bubbletea"
	"github.com/charmbracelet/x/ansi"
)

func setSort(t *testing.T, by int, rev bool) {
	t.Helper()
	oldBy, oldRev := sortBy, sortReverse
	sortBy, sortReverse = by, rev
	t.Cleanup(func() { sortBy, sortReverse = oldBy, oldRev })
}

func sortIndex(name string) int {
	for i, c := range sortColumns {
		if c.name == name {
			return i
		}
	}
	panic(name)
}

func TestSortByColumn(t *testing.T) {
	a, b, c := testPR("web", "zed", 1, false, "", "amy"), testPR("api", "bob", 3, true, "APPROVED"), testPR("Cli", "amy", 2, false, "CHANGES_REQUESTED", "carl")
	a.Additions, b.Additions, c.Additions = 10, 500, 50
	cases := []struct {
		col  string
		rev  bool
		want [3]int
	}{
		{"repo", false, [3]int{3, 2, 1}}, // api, Cli, web: case-insensitive
		{"repo", true, [3]int{1, 2, 3}},
		{"author", false, [3]int{2, 3, 1}},
		{"number", false, [3]int{3, 2, 1}},
		{"size", false, [3]int{3, 2, 1}},
		{"reviewer", false, [3]int{1, 2, 3}}, // no reviewer sorts last
		{"status", false, [3]int{1, 2, 3}},   // review, denied, draft last
	}
	for _, tc := range cases {
		setSort(t, sortIndex(tc.col), tc.rev)
		prs := []PR{a, b, c}
		sortPRs(prs)
		if got := numbers(prs); got[0] != tc.want[0] || got[1] != tc.want[1] || got[2] != tc.want[2] {
			t.Errorf("sort by %s (rev %v) = %v, want %v", tc.col, tc.rev, got, tc.want)
		}
	}
}

func TestPaletteSortTogglesAndMarksHeader(t *testing.T) {
	setSort(t, 0, false)
	m := listViewModel(6, 160)
	m.palette = &commandPalette{query: "sort by repo"}
	cmds := m.paletteCommands()
	if len(cmds) != 1 {
		t.Fatalf("want one sort command, got %+v", cmds)
	}
	next, _ := m.Update(tea.KeyMsg{Type: tea.KeyEnter})
	m = next.(model)
	if sortColumns[sortBy].name != "repo" || sortReverse {
		t.Fatalf("enter should sort by repo")
	}
	if !strings.Contains(ansi.Strip(m.view()), "REPO ↓") {
		t.Fatalf("header should mark the sorted column")
	}
	m.palette = &commandPalette{query: "sort by repo"}
	if cmds := m.paletteCommands(); len(cmds) != 1 || !strings.Contains(cmds[0].desc, "reverse") {
		t.Fatalf("current column should offer reverse, got %+v", cmds)
	}
	next, _ = m.Update(tea.KeyMsg{Type: tea.KeyEnter})
	if !sortReverse || !strings.Contains(ansi.Strip(next.(model).view()), "REPO ↑") {
		t.Fatalf("picking it again should reverse")
	}
}

func TestNarrowListGivesTitleRoom(t *testing.T) {
	m := listViewModel(6, 100)
	lines := strings.Split(ansi.Strip(m.view()), "\n")
	header := lines[2]
	if strings.Contains(header, "BRANCH") || !strings.Contains(header, "REPO") {
		t.Fatalf("branch should drop before repo at 100 cols: %q", header)
	}
	if !strings.Contains(ansi.Strip(m.view()), "with a rather long title that gets") {
		t.Fatalf("title should get room at 100 cols:\n%s", m.view())
	}
}
