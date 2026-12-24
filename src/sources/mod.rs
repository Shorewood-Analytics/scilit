//! The services that know about works. Each one is asked in its own language behind one trait,
//! so the engine can ask all of them at once and treat their answers alike.

pub mod openalex;

use crate::error::Result;
use crate::ids::Ids;
use crate::intent::Topic;
use crate::model::{AuthorHit, Person, Record, SourceId};
use crate::net::Net;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

/// A piece of work in progress that gives a `T` or an error.
pub type Fut<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;

/// What a source can be asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Can {
    /// Finding a person by name.
    People,
    /// Listing the works of a person.
    ByAuthor,
    /// Finding works by words.
    Search,
    /// Describing works named by identifier.
    ByIds,
    /// Listing the works that cite given works.
    Citing,
    /// Listing what given works cite: their reference lists.
    References,
    /// Counting the works that carry a phrase in the title.
    Titled,
    /// Finding the people of a given name who write about a topic.
    PeopleOn,
}

/// The author a request names, as far as the sources know them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Who {
    /// The name, split.
    pub person: Person,
    /// The words typed for the name, folded.
    pub typed: Vec<String>,
    /// The author's record at each source that has one.
    pub hits: Vec<AuthorHit>,
}

impl Who {
    /// The author's key at `source`, if that source knows them.
    #[must_use]
    pub fn key_at(&self, source: SourceId) -> Option<&str> {
        self.hits
            .iter()
            .find(|h| h.source == source)
            .map(|h| h.key.as_str())
    }
}

/// What a source found.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    /// The works, in the source's order.
    pub records: Vec<Record>,
    /// How many the source has in all, when it says.
    pub total: Option<u64>,
    /// Anything a person should know, such as "only the first 2,000 of 5,312 works were read".
    pub notes: Vec<String>,
}

/// One service. A source answers what it can and gives nothing for the rest.
pub trait Source: Send + Sync {
    /// Which service this is.
    fn id(&self) -> SourceId;

    /// Whether the source can be asked for `what`.
    fn can(&self, what: Can) -> bool;

    /// Whether the source could look a work up by one of these identifiers. A publisher's index
    /// knows works by DOI only, a catalogue of books by ISBN. Nothing is sent to find this out.
    fn knows(&self, _ids: &Ids) -> bool {
        true
    }

    /// People whose name fits the typed words, best first.
    fn people<'a>(&'a self, _net: &'a Net, _typed: &'a str) -> Fut<'a, Vec<AuthorHit>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// The people whose name fits `typed` and who wrote about `topic`, each with the number of
    /// their works about it, the most first. This settles which of several people of one name
    /// is meant.
    fn people_on<'a>(
        &'a self,
        _net: &'a Net,
        _typed: &'a [String],
        _topic: &'a Topic,
    ) -> Fut<'a, Vec<(AuthorHit, u32)>> {
        Box::pin(async { Ok(Vec::new()) })
    }

    /// How many works carry `phrase`, word for word, in the title. This tells a name from a
    /// topic: "white matter" stands in thousands of titles, a scholar's name in few.
    fn titled<'a>(&'a self, _net: &'a Net, _phrase: &'a str) -> Fut<'a, u64> {
        Box::pin(async { Ok(0) })
    }

    /// The works of `who`, at most `max`. A source that can list all works of a person does so
    /// and leaves the topic to the engine; one that cannot narrows by the topic itself.
    fn by_author<'a>(
        &'a self,
        _net: &'a Net,
        _who: &'a Who,
        _topic: &'a Topic,
        _max: usize,
    ) -> Fut<'a, Found> {
        Box::pin(async { Ok(Found::default()) })
    }

    /// Works about `topic`, the most fitting first, at most `max`.
    fn search<'a>(&'a self, _net: &'a Net, _topic: &'a Topic, _max: usize) -> Fut<'a, Found> {
        Box::pin(async { Ok(Found::default()) })
    }

    /// The works with these identifiers. Unknown ones are left out.
    fn by_ids<'a>(&'a self, _net: &'a Net, _ids: &'a [Ids]) -> Fut<'a, Found> {
        Box::pin(async { Ok(Found::default()) })
    }

    /// What each of `of` cites, as far as the source knows: one record for each work it knows,
    /// with the keys of the cited works in [`Record::cites`]. A source that describes works
    /// gives their references along with the description, so unless it says otherwise this is
    /// [`Source::by_ids`]. An index of links alone answers here and not there, so that it is
    /// asked when citations are followed and not for every work of a search.
    fn references<'a>(&'a self, net: &'a Net, of: &'a [Ids]) -> Fut<'a, Found> {
        self.by_ids(net, of)
    }

    /// Works that cite any of `of`, the most cited first, at most `max`.
    fn citing<'a>(&'a self, _net: &'a Net, _of: &'a [Ids], _max: usize) -> Fut<'a, Found> {
        Box::pin(async { Ok(Found::default()) })
    }
}

/// The sources asked when a person has set up nothing.
#[must_use]
pub fn defaults() -> Vec<Arc<dyn Source>> {
    vec![Arc::new(openalex::OpenAlex)]
}
