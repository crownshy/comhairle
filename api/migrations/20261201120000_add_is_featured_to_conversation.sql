-- Featured conversations show in a carousel at the top of the home page.
ALTER TABLE conversation ADD COLUMN is_featured BOOLEAN NOT NULL DEFAULT false;
