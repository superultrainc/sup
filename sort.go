package main

import (
	"cmp"
	"sort"
	"strings"
)

// sortColumn orders the list by one column; cmp gives each column's natural direction.
type sortColumn struct {
	name, header string
	cmp          func(a, b PR) int
}

// statusRank puts PRs closest to merging first.
var statusRank = [len(badgeLabels)]int{statusMerging: 0, 1: 1, 4: 2, 3: 3, 2: 4, 5: 5, 0: 6, statusPending: 7}

var sortColumns = []sortColumn{
	{"recently updated", "", func(a, b PR) int { return b.UpdatedAt.Compare(a.UpdatedAt) }},
	{"status", "STATUS", func(a, b PR) int { return cmp.Compare(statusRank[statusKind(a)], statusRank[statusKind(b)]) }},
	{"number", "#", func(a, b PR) int { return cmp.Compare(b.Number, a.Number) }},
	{"repo", "REPO", func(a, b PR) int { return cmpText(a.Repository.Name, b.Repository.Name) }},
	{"title", "TITLE", func(a, b PR) int { return cmpText(a.Title, b.Title) }},
	{"author", "AUTHOR", func(a, b PR) int { return cmpText(a.Author.Login, b.Author.Login) }},
	{"reviewer", "REVIEWER", func(a, b PR) int { return cmpText(getReviewer(a), getReviewer(b)) }},
	{"branch", "BRANCH", func(a, b PR) int { return cmpText(a.HeadRefName, b.HeadRefName) }},
	{"size", "+/-", func(a, b PR) int { return cmp.Compare(b.Additions+b.Deletions, a.Additions+a.Deletions) }},
}

var (
	sortBy      int  // index into sortColumns
	sortReverse bool // picking the current column again flips it
)

// cmpText is case-insensitive A→Z with blanks last.
func cmpText(a, b string) int {
	if (a == "") != (b == "") {
		return cmp.Compare(b, a)
	}
	return strings.Compare(strings.ToLower(a), strings.ToLower(b))
}

func sortPRs(prs []PR) {
	c := sortColumns[sortBy]
	sort.SliceStable(prs, func(i, j int) bool {
		a, b := prs[i], prs[j]
		if sortBy == 0 && a.IsDraft != b.IsDraft {
			return !a.IsDraft
		}
		r := c.cmp(a, b)
		if sortReverse {
			r = -r
		}
		if r != 0 {
			return r < 0
		}
		if !a.UpdatedAt.Equal(b.UpdatedAt) {
			return a.UpdatedAt.After(b.UpdatedAt)
		}
		return prKey(a) < prKey(b)
	})
}

// sortHeader marks the sorted column: ↓ natural order, ↑ reversed.
func sortHeader(h string) string {
	if sortColumns[sortBy].header != h {
		return h
	}
	if sortReverse {
		return h + " ↑"
	}
	return h + " ↓"
}

// sortMsg sorts the list by sortColumns[index], from the palette.
type sortMsg struct{ index int }

func (m model) sortPaletteCommands(q string) []paletteCommand {
	var out []paletteCommand
	for i, c := range sortColumns {
		desc := "Sort by " + c.name
		if i == sortBy {
			desc += " (reverse)"
		}
		if strings.Contains(strings.ToLower(desc+" sort"), q) {
			out = append(out, paletteCommand{"", desc, "Sort", sortMsg{i}})
		}
	}
	return out
}
